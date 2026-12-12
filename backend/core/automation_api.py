"""Versioned local API. Desktop administration and agent access stay separate."""

import asyncio
import json
import hashlib
import hmac
import secrets
import os
from pathlib import Path
from uuid import uuid4

from fastapi import APIRouter, Depends, Header, Query
from fastapi.responses import FileResponse, StreamingResponse

from core import automation as service
from core.automation_models import (ClientRequest, ExportRequest, InspectRequest, PresentationRequest,
                                    PreviewRequest, RenderRequest, SearchRequest, SettingsRequest)
from core.audio_service import get_audio_service

INSTANCE_ID = uuid4().hex
INSTANCE_SECRET = secrets.token_hex(32)
PREFIX = "/api/v1/automation"
router = APIRouter(prefix=PREFIX)


def desktop(x_soundbot_ipc: str = Header(default="")):
    expected = os.getenv("SOUNDBOT_IPC_TOKEN", "")
    if not expected or not hmac.compare_digest(expected.encode(), x_soundbot_ipc.encode()):
        raise service.AutomationError("desktop_required", "Manage automation access in the SoundBot app", 403)


admin = APIRouter(prefix=PREFIX + "/admin", dependencies=[Depends(desktop)])


@router.get("/identity")
def identity(challenge: str = Query(pattern=r"^[a-f0-9]{64}$")):
    proof = hmac.new(bytes.fromhex(INSTANCE_SECRET), challenge.encode(), hashlib.sha256).hexdigest()
    return {"instance_id": INSTANCE_ID, "proof": proof}


def client(authorization: str = Header(default="")):
    scheme, _, token = authorization.partition(" ")
    return service.authenticate(token if scheme.lower() == "bearer" else "")


@router.get("/context")
def context(identity=Depends(client)):
    return {**service.context(identity), "instance_id": INSTANCE_ID}


@router.post("/search")
def search(request: SearchRequest, identity=Depends(client)):
    return service.search(identity, request)


@router.post("/assets/details")
def inspect(request: InspectRequest, identity=Depends(client)):
    return service.inspect(identity, request)


@router.post("/previews", status_code=202)
def previews(request: PreviewRequest, identity=Depends(client)):
    return service.get_service().submit(identity, request.workflow_id, "automation_preview", request.model_dump())


@router.post("/renders", status_code=202)
def render(request: RenderRequest, identity=Depends(client)):
    return service.get_service().submit(identity, request.workflow_id, "automation_render",
                                        request.model_dump(), request.idempotency_key)


@router.post("/exports", status_code=202)
def export(request: ExportRequest, identity=Depends(client)):
    return service.get_service().submit(identity, request.workflow_id, "automation_export",
                                        request.model_dump(), request.idempotency_key)


@router.get("/jobs/{job_id}")
def job(job_id: str, identity=Depends(client)):
    return service.get_service().job(identity, job_id)


@router.post("/jobs/{job_id}/cancel")
def cancel(job_id: str, identity=Depends(client)):
    return service.get_service().cancel(identity, job_id)


class AudioResponse(StreamingResponse):
    async def __call__(self, scope, receive, send):
        try:
            await super().__call__(scope, receive, send)
        finally:
            await asyncio.to_thread(self.close_audio)


@router.get("/media/{artifact_id}")
def media(artifact_id: str, workflow_id: str = Query(pattern=r"^[a-f0-9]{32}$"), identity=Depends(client)):
    blocks, close = service.get_service().audio_blocks(identity, workflow_id, artifact_id)
    response = AudioResponse(blocks, media_type="audio/wav", headers={"Cache-Control": "no-store"})
    response.close_audio = close
    return response


@router.post("/presentation")
def presentation(request: PresentationRequest, identity=Depends(client)):
    return service.get_service().presentation(identity, request)


# The main application's desktop-token middleware protects every /admin route.
@admin.get("/settings")
def settings():
    clients = service._all("SELECT id,name,libraries,enabled,created_at FROM automation_clients WHERE enabled=1 ORDER BY created_at")
    for item in clients:
        item["library_ids"] = json.loads(item.pop("libraries"))
        item["directories"] = service._all("SELECT id,path FROM automation_directories WHERE client_id=?", (item["id"],))
    return {"enabled": service.enabled(), "clients": clients}


@admin.put("/settings")
def set_settings(request: SettingsRequest):
    service._write("UPDATE automation_settings SET value=? WHERE key='enabled'", (json.dumps(request.enabled),))
    if not request.enabled:
        service._write("UPDATE jobs SET cancel_requested=1 WHERE kind LIKE 'automation_%' AND state IN ('pending','running')")
    return settings()


@admin.post("/clients", status_code=201)
def create_client(request: ClientRequest):
    return service.create_client(request)


@admin.delete("/clients/{client_id}")
def revoke_client(client_id: str):
    service.revoke_client(client_id)
    return {"revoked": True}


@admin.get("/presentations")
def presentations():
    worker = service.get_service()
    with worker.lock:
        return {"items": list(worker.presentations)}


@admin.post("/jobs/{job_id}/presentation")
def review_job(job_id: str):
    row = service._one("""SELECT a.workflow_id,a.result,c.id,c.name,c.libraries FROM automation_jobs a
        JOIN automation_clients c ON c.id=a.client_id JOIN jobs j ON j.id=a.job_id
        WHERE a.job_id=? AND j.kind='automation_render' AND j.state='completed'""", (job_id,))
    if not row or not row["result"]:
        raise service.AutomationError("artifact_expired", "Render is unavailable", 404)
    identity = {"id": row["id"], "name": row["name"], "libraries": json.loads(row["libraries"])}
    request = PresentationRequest(workflow_id=row["workflow_id"], result_id=json.loads(row["result"])["result_id"])
    return service.get_service().presentation(identity, request)


@admin.get("/presentations/{presentation_id}")
def presentation_details(presentation_id: str):
    worker = service.get_service()
    with worker.lock:
        item = next((row.copy() for row in worker.presentations if row["id"] == presentation_id), None)
    if item is None:
        raise service.AutomationError("presentation_expired", "This presentation is no longer available", 404)
    query = service._one("SELECT query_json FROM automation_workflows WHERE id=?", (item["workflow_id"],))
    item["query"] = json.loads(query["query_json"]) if query else {}
    if item["result_id"]:
        artifact = service._one("SELECT * FROM automation_artifacts WHERE id=?", (item["result_id"],))
        if artifact is None or not Path(artifact["path"]).is_file():
            raise service.AutomationError("artifact_expired", "Render expired", 404)
        name = service.artifact_name(artifact)
        item["audio"] = {"path": artifact["path"], "filename": name if name.lower().endswith('.wav') else name + '.wav', "duration": artifact["duration"],
                         "sample_rate": artifact["rate"], "channels": artifact["channels"]}
    return item


@admin.get("/results/{result_id}/waveform")
def waveform(result_id: str):
    row = service._one("SELECT path FROM automation_artifacts WHERE id=?", (result_id,))
    if not row or not Path(row["path"]).is_file():
        raise service.AutomationError("artifact_expired", "Render expired", 404)
    with service.get_service().lease(row["path"]):
        return get_audio_service().waveform(Path(row["path"])).to_dict()


class RenderResponse(FileResponse):
    async def __call__(self, scope, receive, send):
        try:
            await super().__call__(scope, receive, send)
        finally:
            self.audio_lease.__exit__(None, None, None)


@admin.get("/results/{result_id}/source")
def source(result_id: str):
    row = service._one("SELECT path FROM automation_artifacts WHERE id=?", (result_id,))
    if not row or not Path(row["path"]).is_file():
        raise service.AutomationError("artifact_expired", "Render expired", 404)
    lease = service.get_service().lease(row["path"])
    lease.__enter__()
    response = RenderResponse(row["path"], media_type="audio/wav", headers={"Cache-Control": "no-store"})
    response.audio_lease = lease
    return response
