"""SoundBot client for the local Audivren Authoring API."""
from __future__ import annotations

import asyncio
import json
import math
import re
import tempfile
from dataclasses import dataclass
from pathlib import Path
from urllib.parse import urlsplit
from uuid import uuid4

import httpx

from core.editing import write_wave

_UPLOAD_LIMIT = 64 * 1024 * 1024
_MAX_RESULTS = 20_000
_PORTS = (53871, 53873, 53879)
_PAIR_CODE = re.compile(r"([0-9]{4,5})-[0-9A-HJKMNP-TV-Z]{4}-[0-9A-HJKMNP-TV-Z]{4}")


@dataclass
class Connection:
    endpoint: str
    token: str
    project: dict
    targets: dict[str, dict]
    banks: list[dict]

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


def _endpoint(port: int) -> str:
    return f"http://127.0.0.1:{port}/aapi/v1"


async def discover() -> list[str]:
    async def probe(client, port):
        url = _endpoint(port)
        try:
            async with client.stream("POST", f"{url}/hello") as response:
                if not response.is_success:
                    return None
                body = bytearray()
                async for chunk in response.aiter_raw(chunk_size=256):
                    body.extend(chunk)
                    if len(body) > 256:
                        return None
                if json.loads(body) == {"service": "audivren-aapi", "version": 1}:
                    return url
        except (httpx.HTTPError, ValueError):
            return None

    async with httpx.AsyncClient(follow_redirects=False, trust_env=False, timeout=0.6) as client:
        endpoints = await asyncio.gather(*(probe(client, port) for port in _PORTS))
    return [endpoint for endpoint in endpoints if endpoint is not None]


async def pair(code: str) -> tuple[str, str]:
    code = code.strip().upper()
    match = _PAIR_CODE.fullmatch(code)
    if not match or not 1024 <= int(match[1]) <= 65535:
        raise ValueError("AAPI_PAIRING_INVALID")
    endpoint = _endpoint(int(match[1]))
    try:
        async with httpx.AsyncClient(follow_redirects=False, trust_env=False, timeout=4) as client:
            grant = _read(await client.post(f"{endpoint}/pair", json={"code": code}))
    except httpx.HTTPError as error:
        raise ValueError("AAPI_CONNECTION_FAILED") from error
    token = grant.get("token")
    if not isinstance(token, str) or not re.fullmatch(r"[0-9a-f]{64}", token):
        raise ValueError("AAPI_INVALID_RESPONSE")
    return endpoint, token


async def connect(url: str, token: str) -> tuple[Connection, dict]:
    if not re.fullmatch(r"http://127\.0\.0\.1:[0-9]{1,5}/aapi/v1/?", url) or not re.fullmatch(r"[0-9a-f]{64}", token):
        raise ValueError("AAPI_INVALID_CONNECTION")
    if not 1024 <= (urlsplit(url).port or 0) <= 65535:
        raise ValueError("AAPI_INVALID_CONNECTION")
    connection = Connection(url.rstrip("/"), token, {}, {}, [])
    try:
        async with connection.client() as client:
            info = await connection._call(client, "api.discover", {})
            if info.get("version") != 1:
                raise ValueError("AAPI_VERSION_UNSUPPORTED")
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
        "host": "audivren", "project": connection.public, "sources": list(connection.targets.values()),
        "banks": connection.banks, "write": info["write"], "endpoint": connection.endpoint,
    }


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
                        "X-Audivren-Filename": "soundbot.wav",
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
    return {"status": "audivren_delivered", "name": name or target["name"], "revision": result["revision"],
            "objects": result["results"]}
