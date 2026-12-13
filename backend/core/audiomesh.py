"""SoundBot client for the local AudioMesh Authoring API."""
from __future__ import annotations

import asyncio
import json
import math
import os
import re
import stat
import sys
import tempfile
from dataclasses import dataclass
from hashlib import sha256
from pathlib import Path
from urllib.parse import urlsplit
from uuid import uuid4

import httpx

from core.audio_service import get_audio_service
from core.editing import write_wave

_UPLOAD_LIMIT = 64 * 1024 * 1024
_SOURCE_LIMIT = 256 * 1024 * 1024
_MAX_RESULTS = 20_000
_LOCAL_CLIENT_ID = uuid4().hex
_BUNDLE_ID = "com.astresonic.audiomesh.studio"
_SESSION_ID = re.compile(r"[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}")
_ENDPOINT = re.compile(r"http://127\.0\.0\.1:[0-9]{1,5}/aapi/v1/?")
_TOKEN = re.compile(r"[0-9a-f]{64}")


@dataclass
class Connection:
    endpoint: str
    token: str
    project: dict
    targets: dict[str, dict]
    banks: list[dict]
    can_read_source: bool = False

    @property
    def public(self) -> dict:
        return {"id": self.project["projectId"], "name": self.project["name"]}

    async def _call(self, client, method, params):
        request = {"jsonrpc": "2.0", "id": uuid4().hex, "method": method, "params": params}
        response = await client.post(f"{self.endpoint}/rpc", json=request)
        payload = _read(response)
        if payload.get("id") != request["id"]:
            raise ValueError("AAPI_INVALID_RESPONSE")
        return payload["result"]

    def client(self):
        return httpx.AsyncClient(
            headers={"Authorization": f"Bearer {self.token}"},
            follow_redirects=False, trust_env=False, timeout=35,
        )

    async def current(self, client):
        project = await self._call(client, "project.get", {})
        if project["sessionId"] != self.project["sessionId"] or project["projectId"] != self.project["projectId"]:
            raise ValueError("SESSION_REVOKED")
        return project

    async def objects(self, client, kind, revision):
        items = []
        cursor = None
        while True:
            params = {"kind": kind, "limit": 100}
            if cursor:
                params["cursor"] = cursor
            page = await self._call(client, "object.list", params)
            if page["revision"] != revision:
                raise ValueError("STALE_REVISION")
            items.extend(page["items"])
            cursor = page["nextCursor"]
            if not cursor:
                return items
            if len(items) >= _MAX_RESULTS:
                raise ValueError("AAPI_OBJECT_LIMIT")


def _read(response):
    if response.is_redirect:
        raise ValueError("AAPI_INVALID_RESPONSE")
    try:
        payload = response.json()
    except ValueError as error:
        raise ValueError("SESSION_REVOKED" if response.status_code == 401 else "AAPI_INVALID_RESPONSE") from error
    if not isinstance(payload, dict):
        raise ValueError("AAPI_INVALID_RESPONSE")
    if response.status_code == 401:
        raise ValueError("SESSION_REVOKED")
    if payload.get("error"):
        error = payload["error"]
        code = error.get("message") or error.get("code")
        raise ValueError(code if isinstance(code, str) and re.fullmatch(r"[A-Z][A-Z0-9_]{2,80}", code) else "AAPI_REQUEST_FAILED")
    if not response.is_success:
        raise ValueError("AAPI_REQUEST_FAILED")
    return payload


def _registry() -> Path:
    override = os.environ.get("AUDIOMESH_AAPI_REGISTRY")
    if override:
        return Path(override)
    if sys.platform == "darwin":
        root = Path.home() / "Library" / "Application Support"
    elif os.name == "nt":
        root = Path(os.environ["LOCALAPPDATA"])
    else:
        root = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local" / "share")
    return root / _BUNDLE_ID / "aapi"


def _instances():
    try:
        registry = _registry()
        directory = registry.lstat()
        if not stat.S_ISDIR(directory.st_mode):
            return []
        if os.name == "posix" and (directory.st_uid != os.getuid() or directory.st_mode & 0o077):
            return []
        entries = []
        for path in registry.iterdir():
            if path.suffix != ".json" or not _SESSION_ID.fullmatch(path.stem):
                continue
            try:
                metadata = path.lstat()
                if not stat.S_ISREG(metadata.st_mode) or metadata.st_size > 1024:
                    continue
                if os.name == "posix" and (metadata.st_uid != os.getuid() or metadata.st_mode & 0o077):
                    continue
                entries.append((metadata.st_mtime_ns, path))
            except OSError:
                continue
        return [path for _, path in sorted(entries, reverse=True)[:32]]
    except (OSError, KeyError):
        return []


async def connect_local() -> tuple[Connection, dict]:
    async with httpx.AsyncClient(trust_env=False, follow_redirects=False, timeout=2) as client:
        for path in await asyncio.to_thread(_instances):
            try:
                with path.open("rb") as file:
                    entry = json.loads(file.read(1025))
                endpoint = entry["endpoint"]
                credential = entry["registrationToken"]
                session = entry["sessionId"]
                if entry["version"] != 1 or session != path.stem or not _valid_endpoint(endpoint) or not _TOKEN.fullmatch(credential):
                    continue
                response = await client.post(endpoint.rstrip("/") + "/connect",
                    headers={"Authorization": f"Bearer {credential}"},
                    json={"sessionId": session, "clientId": _LOCAL_CLIENT_ID, "label": "SoundBot", "write": True})
            except (OSError, ValueError, TypeError, KeyError, httpx.RequestError):
                continue
            if response.status_code == 401 or response.status_code == 404:
                continue
            grant = _read(response)
            connection, public = await connect(endpoint, grant.get("token"))
            if connection.project["sessionId"] != session:
                raise ValueError("SESSION_REVOKED")
            return connection, public
    raise ValueError("AAPI_STUDIO_UNAVAILABLE")


def _valid_endpoint(url: str) -> bool:
    if not _ENDPOINT.fullmatch(url):
        return False
    try:
        return 1024 <= (urlsplit(url).port or 0) <= 65535
    except ValueError:
        return False


async def connect(url: str, token: str) -> tuple[Connection, dict]:
    if not _valid_endpoint(url) or not isinstance(token, str) or not _TOKEN.fullmatch(token):
        raise ValueError("AAPI_INVALID_CONNECTION")
    connection = Connection(url.rstrip("/"), token, {}, {}, [])
    try:
        async with connection.client() as client:
            info = await connection._call(client, "api.discover", {})
            if info.get("version") != 1:
                raise ValueError("AAPI_VERSION_UNSUPPORTED")
            connection.can_read_source = info.get("mediaRead") == "/aapi/v1/media/read"
            project = await connection._call(client, "project.get", {})
            connection.project = project
            units = await connection.objects(client, "workUnits", project["revision"])
            assets = await connection.objects(client, "assets", project["revision"])
            banks = await connection.objects(client, "banks", project["revision"])
    except (httpx.HTTPError, KeyError, TypeError) as error:
        raise ValueError("AAPI_CONNECTION_FAILED") from error
    # A WorkUnit row represents a new delivery target. Existing assets are separate rows.
    names = {item["uuid"]: item["name"].replace("/", "／") for item in units}
    if not names:
        connection.targets["new"] = {"id": "new", "name": project["name"], "path": project["name"], "new": True}
    for unit_id, name in names.items():
        key = f"new:{unit_id}"
        connection.targets[key] = {"id": key, "name": name, "path": f"{name}/{name}", "new": True, "workUnitId": unit_id}
    for item in assets:
        asset = item["object"]
        if asset["channels"] not in (1, 2):
            continue
        name = item["name"].replace("/", "／")
        unit = names.get(item["workUnitId"])
        connection.targets[item["uuid"]] = {
            "id": item["uuid"], "name": name, "path": f"{unit}/{name}" if unit else name, "new": False,
            "assetId": item["uuid"], "hash": asset["sourceHash"], "rate": asset["sampleRateHz"], "channels": asset["channels"],
        }
    connection.banks = [{"id": item["uuid"], "name": item["name"]} for item in banks]
    return connection, {
        "host": "audiomesh", "project": connection.public, "sources": list(connection.targets.values()),
        "banks": connection.banks, "write": info["write"], "endpoint": connection.endpoint,
    }


@dataclass(frozen=True)
class SourceSelection:
    target: Path
    rate: int
    channels: int
    duration: float
    staging: tempfile.TemporaryDirectory

    def check(self) -> None:
        if not self.target.is_file():
            raise ValueError("SOURCE_UNAVAILABLE")


async def read_source(connection: Connection, target: dict) -> SourceSelection:
    if not connection.can_read_source:
        raise ValueError("AAPI_SOURCE_UNSUPPORTED")
    staging = tempfile.TemporaryDirectory(prefix="soundbot-aapi-source-", ignore_cleanup_errors=True)
    complete = False
    try:
        async with connection.client() as client:
            async with client.stream("POST", connection.endpoint + "/media/read", json={
                "assetId": target["assetId"], "expectedSourceHash": target["hash"],
            }) as response:
                if not response.is_success:
                    await response.aread()
                    _read(response)
                extension = {"audio/wav": ".wav", "audio/flac": ".flac"}.get(response.headers.get("content-type"))
                if not extension:
                    raise ValueError("AAPI_INVALID_RESPONSE")
                size = int(response.headers.get("content-length", "0"))
                if not 0 < size <= _SOURCE_LIMIT:
                    raise ValueError("SOURCE_UNAVAILABLE")
                path = Path(staging.name) / f"source{extension}"
                digest = sha256()
                received = 0
                with path.open("xb") as output:
                    async for chunk in response.aiter_raw(chunk_size=1024 * 1024):
                        received += len(chunk)
                        if received > size:
                            raise ValueError("AAPI_INVALID_RESPONSE")
                        digest.update(chunk)
                        output.write(chunk)
                if received != size or digest.hexdigest() != target["hash"]:
                    raise ValueError("SOURCE_HASH_MISMATCH")
        info = await asyncio.to_thread(get_audio_service().probe, path)
        if (info.sample_rate != target["rate"] or info.channels != target["channels"]
                or not info.duration or not 0 < info.duration <= 86400):
            raise ValueError("SOURCE_UNAVAILABLE")
        selection = SourceSelection(path, info.sample_rate, info.channels, info.duration, staging)
        complete = True
        return selection
    except httpx.HTTPError as error:
        raise ValueError("AAPI_CONNECTION_FAILED") from error
    finally:
        if not complete:
            staging.cleanup()


async def deliver(connection, target, tracks, duration, name, bank_id):
    rate = target.get("rate", 48000)
    channels = target.get("channels", 2)
    if not math.isfinite(duration) or duration <= 0 or duration * rate * channels * 3 + 44 > _UPLOAD_LIMIT:
        raise ValueError("INPUT_TOO_LARGE")
    if target["new"] and connection.banks and not any(bank["id"] == bank_id for bank in connection.banks):
        raise ValueError("BANK_REQUIRED")
    try:
        async with connection.client() as client:
            current = await connection.current(client)
            if not target["new"]:
                found = await connection._call(client, "object.get", {"kind": "assets", "uuid": target["assetId"]})
                if found["object"]["sourceHash"] != target["hash"]:
                    raise ValueError("SOURCE_CHANGED")
            with tempfile.TemporaryDirectory(prefix="soundbot-aapi-") as temporary:
                path = Path(temporary) / "soundbot.wav"
                await asyncio.to_thread(write_wave, path, tracks, rate, channels, duration, 24)
                byte_count = path.stat().st_size
                if byte_count > _UPLOAD_LIMIT:
                    raise ValueError("INPUT_TOO_LARGE")
                with path.open("rb") as source:
                    async def blocks():
                        while block := await asyncio.to_thread(source.read, 1024 * 1024):
                            yield block
                    response = await client.post(f"{connection.endpoint}/media", content=blocks(), headers={
                        "Content-Length": str(byte_count), "Content-Type": "audio/wav",
                        "X-AudioMesh-Filename": "soundbot.wav",
                    }, timeout=75)
                receipt = _read(response)
            operation = {"uploadId": receipt["uploadId"]}
            if target["new"]:
                operation.update(type="media.import", displayName=name.strip() or "SoundBot.wav")
                if target.get("workUnitId"):
                    operation["workUnitId"] = target["workUnitId"]
                if bank_id:
                    operation["bankId"] = bank_id
            else:
                operation.update(type="media.replace", assetId=target["assetId"], expectedSourceHash=target["hash"])
            params = {"sessionId": current["sessionId"], "revision": current["revision"],
                      "operationId": uuid4().hex, "label": "SoundBot delivery", "operations": [operation]}
            try:
                result = await connection._call(client, "edit.apply", params)
            except httpx.TimeoutException:
                result = await connection._call(client, "edit.apply", params)
    except (httpx.HTTPError, KeyError, TypeError) as error:
        raise ValueError("AAPI_CONNECTION_FAILED") from error
    if not target["new"]:
        target["hash"] = receipt["sourceHash"]
    return {"status": "audiomesh_delivered", "name": name or target["name"], "revision": result["revision"],
            "objects": result["results"]}
