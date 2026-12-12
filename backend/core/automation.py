"""Scoped local automation, bounded audio work, and reusable render artifacts."""

from __future__ import annotations

import hashlib
import json
import math
import logging
import os
import secrets
import threading
import time
import wave
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path
from uuid import uuid4

import config
from core import catalog, delivery
from core.audio_service import AudioServiceError, get_audio_service
from core.audio_contracts import EFFECT_PARAMETER_LIMITS
from core.automation_security import credential_path, write_private
from core.database import get_db_manager
from core.editing import Clip, Track, write_wave

CACHE_BYTES = 512 * 1024 * 1024
CACHE_TTL = 24 * 3600
MAX_RENDER_SECONDS = 600
MAX_RENDER_BYTES = 256 * 1024 * 1024


def migrate(cursor):
    statements = (
        """CREATE TABLE IF NOT EXISTS automation_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)""",
        "INSERT OR IGNORE INTO automation_settings VALUES ('enabled','false')",
        """CREATE TABLE IF NOT EXISTS automation_clients (
            id TEXT PRIMARY KEY, name TEXT NOT NULL, token_hash TEXT UNIQUE NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1, libraries TEXT NOT NULL,
            created_at REAL NOT NULL)""",
        """CREATE TABLE IF NOT EXISTS automation_directories (
            id TEXT PRIMARY KEY, client_id TEXT NOT NULL REFERENCES automation_clients(id),
            path TEXT NOT NULL, UNIQUE(client_id,path))""",
        """CREATE TABLE IF NOT EXISTS automation_workflows (
            id TEXT PRIMARY KEY, client_id TEXT NOT NULL REFERENCES automation_clients(id),
            project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
            budget REAL NOT NULL, sent_seconds REAL NOT NULL DEFAULT 0,
            sent_bytes INTEGER NOT NULL DEFAULT 0, cache_hits INTEGER NOT NULL DEFAULT 0,
            preview_count INTEGER NOT NULL DEFAULT 0, query_count INTEGER NOT NULL DEFAULT 0,
            query_json TEXT NOT NULL, created_at REAL NOT NULL, updated_at REAL NOT NULL)""",
        """CREATE TABLE IF NOT EXISTS automation_candidates (
            workflow_id TEXT NOT NULL REFERENCES automation_workflows(id) ON DELETE CASCADE,
            file_id TEXT NOT NULL, fingerprint TEXT NOT NULL,
            PRIMARY KEY(workflow_id,file_id))""",
        """CREATE TABLE IF NOT EXISTS automation_jobs (
            job_id TEXT PRIMARY KEY REFERENCES jobs(id) ON DELETE CASCADE,
            client_id TEXT NOT NULL REFERENCES automation_clients(id),
            workflow_id TEXT NOT NULL REFERENCES automation_workflows(id) ON DELETE CASCADE,
            request_key TEXT NOT NULL, request_hash TEXT NOT NULL,
            payload TEXT NOT NULL, result TEXT,
            UNIQUE(client_id,request_key))""",
        """CREATE TABLE IF NOT EXISTS automation_artifacts (
            id TEXT PRIMARY KEY, client_id TEXT NOT NULL REFERENCES automation_clients(id),
            workflow_id TEXT REFERENCES automation_workflows(id) ON DELETE SET NULL,
            cache_key TEXT UNIQUE NOT NULL, path TEXT NOT NULL, kind TEXT NOT NULL,
            sources TEXT NOT NULL, duration REAL NOT NULL, rate INTEGER NOT NULL,
            channels INTEGER NOT NULL, bits INTEGER NOT NULL, created_at REAL NOT NULL,
            accessed_at REAL NOT NULL)""",
        "CREATE INDEX IF NOT EXISTS idx_automation_artifact_age ON automation_artifacts(accessed_at)",
    )
    for statement in statements:
        cursor.execute(statement)


class AutomationError(Exception):
    def __init__(self, code, message, status=400, *, retryable=False, details=None):
        super().__init__(message)
        self.status = status
        self.payload = {"code": code, "message": message, "retryable": retryable, "details": details or {}}


def _one(sql, params=()):
    with get_db_manager().get_cursor() as cursor:
        row = cursor.execute(sql, params).fetchone()
        return dict(row) if row is not None else None


def _all(sql, params=()):
    with get_db_manager().get_cursor() as cursor:
        return [dict(row) for row in cursor.execute(sql, params)]


def _write(sql, params=()):
    with get_db_manager().get_cursor() as cursor:
        return cursor.execute(sql, params).rowcount


def _digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()).hexdigest()


def enabled():
    return _one("SELECT value FROM automation_settings WHERE key='enabled'")["value"] == "true"


def authenticate(token):
    if not enabled() or not token or len(token) > 128:
        raise AutomationError("automation_unauthorized", "Automation access is disabled or revoked", 401)
    row = _one("SELECT id,name,libraries FROM automation_clients WHERE token_hash=? AND enabled=1",
               (hashlib.sha256(token.encode()).hexdigest(),))
    if row is None:
        raise AutomationError("automation_unauthorized", "Automation access is disabled or revoked", 401)
    row["libraries"] = json.loads(row["libraries"])
    return row


def require_client(client_id):
    row = _one("SELECT id,name,libraries FROM automation_clients WHERE id=? AND enabled=1", (client_id,))
    if not enabled() or row is None:
        raise AutomationError("automation_unauthorized", "Automation access is disabled or revoked", 401)
    row["libraries"] = json.loads(row["libraries"])
    return row


def _library(client, library_id):
    if library_id not in client["libraries"]:
        raise AutomationError("library_forbidden", "This library is outside the client's access", 403)
    if not get_db_manager().get_project(library_id):
        raise AutomationError("library_unavailable", "The authorized library is unavailable", 404)


def _workflow(client, workflow_id):
    row = _one("SELECT * FROM automation_workflows WHERE id=? AND client_id=?", (workflow_id, client["id"]))
    if row is None:
        raise AutomationError("workflow_not_found", "Search the library to start a workflow", 404)
    _library(client, row["project_id"])
    return row


def _candidate(workflow, file_id):
    candidate = _one("SELECT fingerprint FROM automation_candidates WHERE workflow_id=? AND file_id=?",
                     (workflow["id"], file_id))
    if candidate is None:
        raise AutomationError("asset_not_selected", "Search or inspect this asset before requesting audio", 404)
    row = get_db_manager().get_file_by_uuid(file_id, workflow["project_id"])
    if row is None:
        raise AutomationError("asset_unavailable", "The asset is no longer in the library", 404)
    try:
        fingerprint = get_audio_service().fingerprint(row.path).source_key
    except (OSError, ValueError, AudioServiceError) as error:
        raise AutomationError("asset_unavailable", "The audio source is unavailable", 404) from error
    if candidate["fingerprint"] and fingerprint != candidate["fingerprint"]:
        raise AutomationError("source_changed", "The source changed; refresh its library metadata and search again", 409)
    if not candidate["fingerprint"]:
        _write("UPDATE automation_candidates SET fingerprint=? WHERE workflow_id=? AND file_id=? AND fingerprint=''",
               (fingerprint, workflow["id"], file_id))
    return row, fingerprint


def context(client):
    libraries = []
    for library_id in client["libraries"]:
        library = get_db_manager().get_project(library_id)
        if library:
            libraries.append({"id": library_id, "name": library["name"]})
    directories = _all("SELECT id,path FROM automation_directories WHERE client_id=?", (client["id"],))
    return {"connected": True, "version": config.APP_VERSION, "libraries": libraries,
            "builtin_effect_parameters": EFFECT_PARAMETER_LIMITS,
            "output_directories": [{"id": row["id"], "name": Path(row["path"]).name} for row in directories],
            "defaults": {"search_page": 20, "preview_seconds": 6, "preview_batch": 3,
                         "audio_budget_seconds": 60, "review_rounds": 3, "review_candidates": 9},
            "capabilities": {"keyword_search": True, "audio_preview": True, "mix_render": True,
                             "builtin_effects": ["eq", "compressor", "reverb", "normalize"],
                             "preview_max_seconds": 30, "render_tracks": 32, "render_clips": 128,
                             "render_max_seconds": MAX_RENDER_SECONDS, "render_max_bytes": MAX_RENDER_BYTES}}


def search(client, request):
    _library(client, request.library_id)
    params = request.model_dump(include={"query", "folder", "tag", "group", "ucs", "favorite", "audio_format",
                                         "channels", "min_duration", "max_duration"})
    query_key = _digest([request.library_id, params])
    cursor = None
    if request.cursor:
        try:
            decoded = json.loads(request.cursor)
            cursor = decoded["position"]
            if (decoded["query"] != query_key or not isinstance(cursor, list) or len(cursor) != 2
                    or not isinstance(cursor[0], (str, int, float)) or not isinstance(cursor[1], int)):
                raise ValueError
            if isinstance(cursor[0], float) and not math.isfinite(cursor[0]):
                raise ValueError
        except (ValueError, KeyError, TypeError) as error:
            raise AutomationError("invalid_cursor", "Use the cursor returned for the same query") from error
    if request.workflow_id:
        workflow = _workflow(client, request.workflow_id)
        if workflow["project_id"] != request.library_id:
            raise AutomationError("workflow_library_mismatch", "A workflow belongs to one library", 409)
        workflow_id = workflow["id"]
    else:
        workflow_id = uuid4().hex
        _write("""INSERT INTO automation_workflows(id,client_id,project_id,budget,query_json,created_at,updated_at)
            VALUES(?,?,?,?,?,?,?)""", (workflow_id, client["id"], request.library_id,
                                      request.audio_budget_seconds, json.dumps(params), time.time(), time.time()))
    page = catalog.list_items(get_db_manager(), request.library_id, **params, cursor=cursor, limit=request.limit)
    with get_db_manager().get_cursor() as cur:
        cur.executemany("""INSERT INTO automation_candidates VALUES(?,?,?) ON CONFLICT(workflow_id,file_id)
            DO UPDATE SET fingerprint=excluded.fingerprint""",
            ((workflow_id, item["id"], item["source_fingerprint"] or "") for item in page["files"]))
        cur.execute("UPDATE automation_workflows SET query_json=?,query_count=query_count+1,updated_at=? WHERE id=?",
                    (json.dumps(params), time.time(), workflow_id))
    fields = ("id", "filename", "title", "duration", "sample_rate", "channels", "format", "ucs", "missing")
    items = [{**{key: item[key] for key in fields}, "tags": [str(tag)[:100] for tag in item["tags"][:6]],
              "description": (item["description"] or "")[:160]} for item in page["files"]]
    for item in items:
        item["title"] = (item["title"] or "")[:240]
    next_cursor = json.dumps({"query": query_key, "position": page["next_cursor"]}) if page["next_cursor"] else None
    return {"workflow_id": workflow_id, "library_id": request.library_id, "files": items,
            "next_cursor": next_cursor, "has_more": bool(next_cursor), "audio_decoded_seconds": 0}


def inspect(client, request):
    workflow = _workflow(client, request.workflow_id)
    items = []
    for file_id in dict.fromkeys(request.asset_ids):
        page = catalog.list_items(get_db_manager(), workflow["project_id"], file_id=file_id, limit=1)
        if not page["files"]:
            raise AutomationError("asset_unavailable", "The asset is no longer in the library", 404)
        item = page["files"][0]
        _write("INSERT OR IGNORE INTO automation_candidates VALUES(?,?,?)",
               (workflow["id"], file_id, item["source_fingerprint"] or ""))
        items.append({key: item[key] for key in ("id", "filename", "title", "description", "keywords", "tags",
                                                "ucs", "duration", "sample_rate", "channels", "format", "missing")})
        items[-1]["description"] = (item["description"] or "")[:2000]
        items[-1]["keywords"] = (item["keywords"] or "")[:2000]
        items[-1]["tags"] = [str(tag)[:100] for tag in item["tags"][:100]]
    return {"workflow_id": workflow["id"], "files": items}


def artifact_name(artifact):
    row = _one("SELECT payload FROM automation_jobs WHERE job_id=?", (artifact["cache_key"],)) if artifact["kind"] == "render" else None
    return json.loads(row["payload"]).get("name", "SoundBot mix") if row else "SoundBot mix"


class AutomationService:
    def __init__(self):
        self.preview_pool = ThreadPoolExecutor(max_workers=2, thread_name_prefix="soundbot-agent-preview")
        self.render_pool = ThreadPoolExecutor(max_workers=1, thread_name_prefix="soundbot-agent-render")
        self.preview_slots = threading.BoundedSemaphore(10)
        self.render_slots = threading.BoundedSemaphore(9)
        self.lock = threading.RLock()
        self.stopping = threading.Event()
        self.leases = {}
        self.presentations = []
        self.cache_locks = [threading.Lock() for _ in range(16)]

    def close(self):
        self.stopping.set()
        self.preview_pool.shutdown(wait=True, cancel_futures=False)
        self.render_pool.shutdown(wait=True, cancel_futures=False)

    def _check(self, client_id, job_id=None):
        if self.stopping.is_set():
            raise AutomationError("job_cancelled", "The automation service is stopping", 409)
        if job_id:
            job = get_db_manager().get_job(job_id)
            if not job or job["cancel_requested"]:
                raise AutomationError("job_cancelled", "The task was cancelled", 409)
        require_client(client_id)

    def submit(self, client, workflow_id, kind, payload, request_key=None):
        workflow = _workflow(client, workflow_id)
        payload_hash = _digest([kind, payload])
        request_key = request_key or uuid4().hex
        pool, slots = (self.preview_pool, self.preview_slots) if kind == "automation_preview" else (self.render_pool, self.render_slots)
        with self.lock:
            previous = _one("SELECT job_id,request_hash FROM automation_jobs WHERE client_id=? AND request_key=?",
                            (client["id"], request_key))
            if previous:
                if previous["request_hash"] != payload_hash:
                    raise AutomationError("idempotency_conflict", "This request key already identifies another operation", 409)
                return self.job(client, previous["job_id"])
            self._check(client["id"])
            if not slots.acquire(blocking=False):
                raise AutomationError("automation_busy", "The audio task queue is full", 429,
                                      retryable=True, details={"retry_after_seconds": 2})
            try:
                with get_db_manager().get_cursor() as cur:
                    job_id = str(uuid4())
                    cur.execute("INSERT INTO jobs(id,project_id,kind,stage,total) VALUES(?,?,?,'queued',1)",
                                (job_id, workflow["project_id"], kind))
                    cur.execute("INSERT INTO automation_jobs(job_id,client_id,workflow_id,request_key,request_hash,payload) VALUES(?,?,?,?,?,?)",
                                (job_id, client["id"], workflow_id, request_key, payload_hash, json.dumps(payload)))
                pool.submit(self._execute, client["id"], job_id, kind, payload, slots)
            except Exception:
                if 'job_id' in locals():
                    get_db_manager().update_job(job_id, state="failed", stage="failed",
                                                error_code="submission_failed", error_message="Unable to queue task")
                slots.release()
                raise
        return self.job(client, job_id)

    def _execute(self, client_id, job_id, kind, payload, slots):
        try:
            self._check(client_id, job_id)
            get_db_manager().update_job(job_id, state="running", stage="decoding" if kind == "automation_preview" else "rendering")
            operation = {"automation_preview": self._previews, "automation_render": self._render,
                         "automation_export": self._export}[kind]
            result = operation(require_client(client_id), job_id, payload)
            _write("UPDATE automation_jobs SET result=? WHERE job_id=?", (json.dumps(result), job_id))
            get_db_manager().update_job(job_id, state="completed", stage="done", processed=1, total=1)
        except Exception as error:
            if not isinstance(error, (AutomationError, ValueError, AudioServiceError)):
                logging.getLogger("soundbot.automation").exception("Automation audio task failed")
            code = (error.payload["code"] if isinstance(error, AutomationError) else error.code
                    if isinstance(error, AudioServiceError) else "audio_processing_failed")
            message = str(error) if isinstance(error, (AutomationError, ValueError, AudioServiceError)) else "The audio operation failed"
            get_db_manager().update_job(job_id, state="cancelled" if code == "job_cancelled" else "failed",
                                        stage="cancelled" if code == "job_cancelled" else "failed",
                                        error_code=code, error_message=message[:500])
        finally:
            slots.release()
            try:
                self.cleanup()
            except OSError:
                logging.getLogger("soundbot.automation").exception("Automation cache cleanup deferred")

    def job(self, client, job_id):
        row = _one("""SELECT j.*,a.workflow_id,a.result FROM jobs j JOIN automation_jobs a ON a.job_id=j.id
            WHERE j.id=? AND a.client_id=?""", (job_id, client["id"]))
        if row is None:
            raise AutomationError("job_not_found", "The automation task is unavailable", 404)
        workflow = _workflow(client, row["workflow_id"])
        return {"job_id": job_id, "workflow_id": workflow["id"], "state": row["state"], "stage": row["stage"],
                "processed": row["processed"], "total": row["total"],
                "result": json.loads(row["result"]) if row["result"] else None,
                "error": {"code": row["error_code"], "message": row["error_message"]} if row["error_code"] else None,
                "usage": {key: workflow[key] for key in ("budget", "sent_seconds", "sent_bytes", "preview_count", "cache_hits", "query_count")}}

    def cancel(self, client, job_id):
        self.job(client, job_id)
        _write("UPDATE jobs SET cancel_requested=1 WHERE id=? AND state IN ('pending','running')", (job_id,))
        return self.job(client, job_id)

    def artifact(self, client, artifact_id):
        row = _one("SELECT * FROM automation_artifacts WHERE id=? AND client_id=?", (artifact_id, client["id"]))
        if row is None or not Path(row["path"]).is_file():
            raise AutomationError("artifact_expired", "The audio artifact expired; prepare the preview or render again", 404)
        for source in json.loads(row["sources"]):
            _library(client, source["library_id"])
            record = get_db_manager().get_file_by_uuid(source["file_id"], source["library_id"])
            try:
                unchanged = record is not None and get_audio_service().fingerprint(record.path).source_key == source["fingerprint"]
            except (OSError, ValueError, AudioServiceError):
                unchanged = False
            if not unchanged:
                raise AutomationError("source_changed", "A source changed; refresh and render again", 409)
        return row

    def _register(self, client, workflow, path, kind, cache_key, sources, final_path):
        with wave.open(str(path), "rb") as audio:
            duration = audio.getnframes() / audio.getframerate()
            rate, channels, bits = audio.getframerate(), audio.getnchannels(), audio.getsampwidth() * 8
        artifact_id = uuid4().hex
        now = time.time()
        for source in sources:
            _, fingerprint = _candidate(workflow, source["file_id"])
            if fingerprint != source["fingerprint"]:
                raise AutomationError("source_changed", "A source changed while rendering; search and render again", 409)
        with get_db_manager().get_cursor() as cur:
            cur.execute("""INSERT INTO automation_artifacts VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)""",
                        (artifact_id, client["id"], workflow["id"], cache_key, str(final_path), kind,
                         json.dumps(sources), duration, rate, channels, bits, now, now))
            os.replace(path, final_path)
            cur.execute("DELETE FROM render_files WHERE path=?", (str(path),))
        return self._public_artifact(_one("SELECT * FROM automation_artifacts WHERE id=?", (artifact_id,)))

    @staticmethod
    def _public_artifact(row):
        return {"result_id": row["id"], "duration": row["duration"], "sample_rate": row["rate"],
                "channels": row["channels"], "bits": row["bits"], "media_url": f"/media/{row['id']}"}

    def _write_audio(self, client, job_id, path, tracks, rate, channels, duration, bits, finalize):
        last_check = 0
        last_progress = 0

        def check():
            nonlocal last_check
            now = time.monotonic()
            if now - last_check >= 0.15:
                self._check(client["id"], job_id)
                last_check = now

        def progress(frames):
            nonlocal last_progress
            if time.monotonic() - last_progress >= 0.25:
                get_db_manager().update_job(job_id, processed=frames, total=max(1, round(duration * rate)))
                last_progress = time.monotonic()

        with delivery.staging(path.parent) as stage:
            write_wave(stage, tracks, rate, channels, duration, bits, cancel_check=check, on_progress=progress)
            self._check(client["id"], job_id)
            delivery._sync_file(stage)
            _write("UPDATE render_files SET state='automation',target=? WHERE path=?", (str(path), str(stage)))
            return finalize(stage)

    def _previews(self, client, job_id, payload):
        workflow = _workflow(client, payload["workflow_id"])
        previews = []
        root = config.get_user_data_dir() / "cache" / "automation"
        root.mkdir(parents=True, exist_ok=True)
        for requested in payload["clips"]:
            self._check(client["id"], job_id)
            if requested.get("asset_id"):
                record, fingerprint = _candidate(workflow, requested["asset_id"])
                path = Path(record.path)
                info = get_audio_service().probe(path)
                sources = [{"library_id": workflow["project_id"], "file_id": record.file_uuid, "fingerprint": fingerprint}]
                name = record.filename
            else:
                artifact = self.artifact(client, requested["result_id"])
                if any(source["library_id"] != workflow["project_id"] for source in json.loads(artifact["sources"])):
                    raise AutomationError("workflow_library_mismatch", "Preview a result from the same library", 403)
                path = Path(artifact["path"])
                info = get_audio_service().probe(path)
                sources = json.loads(artifact["sources"])
                name = artifact_name(artifact)
                fingerprint = get_audio_service().fingerprint(path).source_key
            start = requested["start"]
            duration = min(requested["duration"], info.duration - start)
            if duration <= 0:
                raise AutomationError("invalid_audio_range", "The requested preview is outside the audio")
            rate, channels = min(48000, info.sample_rate), min(2, info.channels)
            key = _digest(["preview-v1", client["id"], str(path), fingerprint, start, duration, rate, channels])
            # Serialize only cache construction. Search, job status, cancellation,
            # and UI requests never wait for decoding under the service lock.
            with self.cache_locks[int(key[:2], 16) % len(self.cache_locks)], self.lease(str(path)):
                cached = _one("SELECT * FROM automation_artifacts WHERE cache_key=?", (key,))
                if cached and Path(cached["path"]).is_file():
                    result = self._public_artifact(cached)
                    _write("UPDATE automation_workflows SET cache_hits=cache_hits+1 WHERE id=?", (workflow["id"],))
                else:
                    if cached:
                        _write("DELETE FROM automation_artifacts WHERE id=?", (cached["id"],))
                    output = root / f"{uuid4().hex}.wav"
                    try:
                        result = self._write_audio(client, job_id, output, [Track((Clip(path, 0, duration, offset=start),))],
                                          rate, channels, duration, 16,
                                          lambda stage: self._register(client, workflow, stage, "preview", key, sources, output))
                    except BaseException:
                        output.unlink(missing_ok=True)
                        raise
            previews.append({**result, "asset_id": requested.get("asset_id"), "source_result_id": requested.get("result_id"),
                             "name": name, "start": start, "source_channels": info.channels})
        return {"previews": previews}

    def _render(self, client, job_id, payload):
        from core.automation_models import RenderRequest
        from core.media_api import MixRequest, _mix_request

        request = RenderRequest.model_validate(payload)
        workflow = _workflow(client, request.workflow_id)
        if sum(len(track.clips) for track in request.tracks) > 128:
            raise AutomationError("invalid_mix", "A mix supports at most 128 clips")
        sources = []
        for file_id in dict.fromkeys(clip.file_id for track in request.tracks for clip in track.clips):
            record, fingerprint = _candidate(workflow, file_id)
            sources.append({"library_id": workflow["project_id"], "file_id": file_id, "fingerprint": fingerprint})
        mix_request = MixRequest(project_id=workflow["project_id"], tracks=[track.model_dump() for track in request.tracks],
                                 rate=request.rate, channels=request.channels)
        tracks, duration = _mix_request(mix_request)
        if duration > MAX_RENDER_SECONDS or duration * request.rate * request.channels * (request.bits // 8) > MAX_RENDER_BYTES:
            raise AutomationError("render_too_large", "A render is limited to 10 minutes and 256 MiB; split this mix")
        root = config.get_user_data_dir() / "cache" / "automation"
        root.mkdir(parents=True, exist_ok=True)
        path = root / f"{uuid4().hex}.wav"
        try:
            result = self._write_audio(client, job_id, path, tracks, request.rate, request.channels, duration, request.bits,
                                      lambda stage: self._register(client, workflow, stage, "render", job_id, sources, path))
        except BaseException:
            path.unlink(missing_ok=True)
            raise
        result["name"] = request.name
        return result

    def _export(self, client, job_id, payload):
        workflow = _workflow(client, payload["workflow_id"])
        directory = _one("SELECT path FROM automation_directories WHERE id=? AND client_id=?",
                         (payload["directory_id"], client["id"]))
        if directory is None:
            raise AutomationError("directory_forbidden", "Choose an authorized output directory", 403)
        if Path(directory["path"]).resolve(strict=True) != Path(directory["path"]):
            raise AutomationError("directory_changed", "The output directory changed; authorize it again", 409)
        artifact = self.artifact(client, payload["result_id"])
        if artifact["kind"] != "render" or artifact["workflow_id"] != workflow["id"]:
            raise AutomationError("invalid_render", "Export a completed render from this workflow")

        def validate():
            self._check(client["id"], job_id)
            self.artifact(client, artifact["id"])

        with self.lease(artifact["path"]):
            target = delivery.publish_file(directory["path"], payload["name"], Path(artifact["path"]), validate=validate,
                                           cancel_check=lambda: self._check(client["id"], job_id))
        return {"path": str(target), "name": target.name, "result_id": artifact["id"],
                "duration": artifact["duration"], "sample_rate": artifact["rate"],
                "channels": artifact["channels"], "bits": artifact["bits"]}

    @contextmanager
    def lease(self, path):
        with self.lock:
            self.leases[path] = self.leases.get(path, 0) + 1
        try:
            yield
        finally:
            with self.lock:
                count = self.leases[path] - 1
                if count:
                    self.leases[path] = count
                else:
                    self.leases.pop(path)

    def audio_blocks(self, client, workflow_id, artifact_id, *, charge=True):
        workflow = _workflow(client, workflow_id)
        artifact = self.artifact(client, artifact_id)
        seconds = artifact["duration"]
        if artifact["kind"] != "preview":
            raise AutomationError("preview_required", "Request a short preview before reading audio")
        sources = json.loads(artifact["sources"])
        if any(source["library_id"] != workflow["project_id"] for source in sources):
            raise AutomationError("workflow_library_mismatch", "This preview belongs to another library", 403)
        lease = self.lease(artifact["path"])
        with self.lock:
            lease.__enter__()
            try:
                byte_count = Path(artifact["path"]).stat().st_size
            except OSError as error:
                lease.__exit__(None, None, None)
                raise AutomationError("artifact_expired", "The preview expired; prepare it again", 404) from error
            if charge:
                changed = _write("""UPDATE automation_workflows SET sent_seconds=sent_seconds+?,preview_count=preview_count+1
                    WHERE id=? AND sent_seconds+?<=budget+0.0001""", (seconds, workflow_id, seconds))
                if not changed:
                    lease.__exit__(None, None, None)
                    raise AutomationError("audio_budget_exceeded", "The workflow's audio budget is exhausted", 409,
                                          details={"budget_seconds": workflow["budget"], "sent_seconds": workflow["sent_seconds"]})
            _write("UPDATE automation_artifacts SET accessed_at=? WHERE id=?", (time.time(), artifact_id))

        sent, closed = 0, False

        def close():
            nonlocal closed
            with self.lock:
                if closed:
                    return
                closed = True
                try:
                    if charge:
                        delivered_seconds = seconds * min(1, sent / max(1, byte_count))
                        _write("""UPDATE automation_workflows SET sent_seconds=MAX(0,sent_seconds-?),
                            sent_bytes=sent_bytes+?,updated_at=? WHERE id=?""",
                            (seconds - delivered_seconds, sent, time.time(), workflow_id))
                finally:
                    lease.__exit__(None, None, None)

        def blocks():
            nonlocal sent
            try:
                with Path(artifact["path"]).open("rb") as handle:
                    while chunk := handle.read(65536):
                        self._check(client["id"])
                        sent += len(chunk)
                        yield chunk
            finally:
                close()
        return blocks(), close

    def presentation(self, client, request):
        workflow = _workflow(client, request.workflow_id)
        if request.asset_id:
            _candidate(workflow, request.asset_id)
        if request.result_id:
            self.artifact(client, request.result_id)
        message = {"id": uuid4().hex, "client_name": client["name"], "library_id": workflow["project_id"],
                   "workflow_id": workflow["id"], "asset_id": request.asset_id, "result_id": request.result_id}
        with self.lock:
            self.presentations = [*self.presentations[-31:], message]
        return {"presentation_id": message["id"], "status": "available_in_soundbot"}

    def cleanup(self):
        with self.lock:
            active = {row["workflow_id"] for row in _all("""SELECT DISTINCT a.workflow_id FROM automation_jobs a
                JOIN jobs j ON j.id=a.job_id WHERE j.state IN ('pending','running')""")}
            rows = _all("SELECT id,path,accessed_at,workflow_id FROM automation_artifacts ORDER BY accessed_at DESC")
            used = 0
            for row in rows:
                path = Path(row["path"])
                if str(path) in self.leases or row["workflow_id"] in active:
                    continue
                size = path.stat().st_size if path.is_file() else 0
                used += size
                if used <= CACHE_BYTES and time.time() - row["accessed_at"] < CACHE_TTL and size:
                    continue
                # Only paths registered in this dedicated cache are eligible.
                root = config.get_user_data_dir() / "cache" / "automation"
                if path.parent == root and path.suffix == ".wav":
                    path.unlink(missing_ok=True)
                    _write("DELETE FROM automation_artifacts WHERE id=?", (row["id"],))

    def cache_entries(self, *, execute=False, paths=None):
        """Expose only registered cache files to the app's cleanup center."""
        entries = []
        with self.lock:
            active = {row["workflow_id"] for row in _all("""SELECT DISTINCT a.workflow_id FROM automation_jobs a
                JOIN jobs j ON j.id=a.job_id WHERE j.state IN ('pending','running')""")}
            root = config.get_user_data_dir() / "cache" / "automation"
            for row in _all("SELECT id,path,workflow_id FROM automation_artifacts"):
                path = Path(row["path"])
                if path.parent != root or path.suffix != ".wav" or path.is_symlink():
                    continue
                eligible = row["path"] not in self.leases and row["workflow_id"] not in active
                size = path.stat().st_size if path.is_file() else 0
                removed = bool(execute and eligible and (paths is None or row["path"] in paths))
                if removed:
                    path.unlink(missing_ok=True)
                    _write("DELETE FROM automation_artifacts WHERE id=?", (row["id"],))
                entries.append({"path": row["path"], "bytes": size, "reason": "自动化试听与渲染缓存",
                                "eligible": eligible, "removed": removed})
        return entries


_service = None
_service_lock = threading.Lock()


def get_service():
    global _service
    with _service_lock:
        if _service is None:
            _service = AutomationService()
    return _service


def close_service():
    global _service
    if _service is not None:
        _service.close()
        _service = None


def create_client(request):
    libraries = list(dict.fromkeys(request.library_ids))
    if any(not get_db_manager().get_project(library_id) for library_id in libraries):
        raise AutomationError("library_unavailable", "Choose existing libraries", 404)
    try:
        paths = [Path(value).expanduser().resolve(strict=True) for value in dict.fromkeys(request.directories)]
    except (OSError, ValueError) as error:
        raise AutomationError("invalid_directory", "Choose available output directories") from error
    if any(not path.is_dir() for path in paths):
        raise AutomationError("invalid_directory", "Choose existing output directories")
    client_id, token = uuid4().hex, secrets.token_hex(32)
    write_private(credential_path(client_id), {"client_id": client_id, "token": token})
    try:
        with get_db_manager().get_cursor() as cur:
            cur.execute("INSERT INTO automation_clients(id,name,token_hash,libraries,created_at) VALUES(?,?,?,?,?)",
                        (client_id, request.name.strip(), hashlib.sha256(token.encode()).hexdigest(), json.dumps(libraries), time.time()))
            cur.executemany("INSERT INTO automation_directories VALUES(?,?,?)",
                            ((uuid4().hex, client_id, str(path)) for path in paths))
            cur.execute("UPDATE automation_settings SET value='true' WHERE key='enabled'")
    except Exception:
        credential_path(client_id).unlink(missing_ok=True)
        raise
    return {"id": client_id, "name": request.name.strip()}


def revoke_client(client_id):
    if not _write("UPDATE automation_clients SET enabled=0 WHERE id=?", (client_id,)):
        raise AutomationError("client_not_found", "This automation client is unavailable", 404)
    _write("""UPDATE jobs SET cancel_requested=1 WHERE id IN
        (SELECT job_id FROM automation_jobs WHERE client_id=?) AND state IN ('pending','running')""", (client_id,))
    credential_path(client_id).unlink(missing_ok=True)
