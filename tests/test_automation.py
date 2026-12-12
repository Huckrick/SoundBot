"""Exercise local automation with synthetic audio and the official MCP client."""

from __future__ import annotations

import asyncio
import base64
import io
import json
import math
import os
import sqlite3
import socket
import struct
import sys
import tempfile
import threading
import time
import unittest
import wave
from pathlib import Path
from unittest.mock import patch

from fastapi.testclient import TestClient

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "backend"))
import main
from core import automation, catalog, delivery
from core.automation_api import INSTANCE_ID, INSTANCE_SECRET
from core.automation_models import PreviewRequest
from core.automation_security import credential_path, publish_instance, read_private
from core.database import AudioFileRecord, DatabaseManager, get_db_manager, reset_db_manager


def tone(path, channels=1):
    with wave.open(str(path), "wb") as handle:
        handle.setparams((channels, 2, 48000, 0, "NONE", "not compressed"))
        handle.writeframes(b"".join(struct.pack("<h", round(6000 * math.sin(2 * math.pi * 440 * n / 48000)))
                                  * channels for n in range(48000)))
    return path


class AutomationTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.env = patch.dict(os.environ, {"SOUNDBOT_USER_DATA_DIR": str(self.root / "data"),
                                         "SOUNDBOT_REQUIRE_DESKTOP_TOKEN": "1", "SOUNDBOT_IPC_TOKEN": "desktop"})
        self.env.start()
        self.addCleanup(self.env.stop)
        reset_db_manager()
        self.client = TestClient(main.app)
        self.client.__enter__()
        self.addCleanup(self.client.__exit__, None, None, None)
        self.desktop = {"X-SoundBot-IPC": "desktop"}
        self.output = self.root / "输出 日本語"
        self.output.mkdir()
        source = tone(self.root / "Metal удар 中文.wav", 2)
        job = catalog.create_import(get_db_manager(), "default", paths=[str(source)])
        catalog.run_import(get_db_manager(), job)
        self.source = source
        self.source_bytes = source.read_bytes()
        self.asset = catalog.list_items(get_db_manager(), "default")["files"][0]["id"]
        response = self.client.post("/api/v1/automation/admin/clients", headers=self.desktop,
                                    json={"name": "Test Codex", "library_ids": ["default"], "directories": [str(self.output)]})
        self.assertEqual(response.status_code, 201, response.text)
        self.client_id = response.json()["id"]
        token = read_private(credential_path(self.client_id))["token"]
        self.headers = {"Authorization": f"Bearer {token}"}
        self.workflow = self.post("/search", {"library_id": "default"})["workflow_id"]

    def test_database_shutdown_closes_connections_from_all_threads(self):
        database_path = self.root / "connection-lifecycle.db"
        manager = DatabaseManager(str(database_path))
        self.addCleanup(manager.close)
        connections = [manager._get_connection()]
        workers = [threading.Thread(target=lambda: connections.append(manager._get_connection()))
                   for _ in range(3)]
        for worker in workers:
            worker.start()
        for worker in workers:
            worker.join()
        self.assertEqual(len({id(connection) for connection in connections}), 4)
        manager.close()
        manager.close()
        for connection in connections:
            with self.assertRaises(sqlite3.ProgrammingError):
                connection.execute("SELECT 1")
        with self.assertRaises(RuntimeError):
            manager._get_connection()
        database_path.unlink()

    def post(self, path, payload, status=200):
        response = self.client.post("/api/v1/automation" + path, json=payload, headers=self.headers)
        self.assertEqual(response.status_code, status, response.text)
        return response.json()

    def wait(self, job, expected="completed"):
        end = time.monotonic() + 10
        while job["state"] in {"pending", "running"} and time.monotonic() < end:
            time.sleep(.02)
            response = self.client.get("/api/v1/automation/jobs/" + job["job_id"], headers=self.headers)
            self.assertEqual(response.status_code, 200, response.text)
            job = response.json()
        self.assertEqual(job["state"], expected, job)
        return job

    def preview(self, duration=.25, **extra):
        return self.wait(self.post("/previews", {"workflow_id": self.workflow,
                         "clips": [{"asset_id": self.asset, "duration": duration}], **extra}, 202))

    def render(self, key="render-one"):
        return self.wait(self.post("/renders", {"workflow_id": self.workflow, "idempotency_key": key,
                         "tracks": [{"clips": [{"file_id": self.asset, "offset": .1, "duration": .5,
                                                 "gain": -3, "fade_in": .05}]}]}, 202))

    def test_scopes_desktop_separation_and_revoke(self):
        self.assertEqual(self.client.get("/api/v1/automation/context").status_code, 401)
        self.assertEqual(self.client.get("/api/v1/automation/admin/settings", headers=self.headers).status_code, 403)
        self.assertEqual(self.client.get("/api/v1/projects", headers=self.headers).status_code, 403)
        with patch.dict(os.environ, {"SOUNDBOT_REQUIRE_DESKTOP_TOKEN": "0", "SOUNDBOT_IPC_TOKEN": ""}):
            self.assertEqual(self.client.get("/api/v1/automation/admin/settings").status_code, 403)
        self.post("/search", {"library_id": "other"}, 403)
        self.assertEqual(self.client.delete("/api/v1/automation/admin/clients/" + self.client_id,
                                           headers=self.desktop).status_code, 200)
        self.assertEqual(self.client.get("/api/v1/automation/context", headers=self.headers).status_code, 401)
        self.assertFalse(credential_path(self.client_id).exists())

    def test_pagination_no_audio_and_query_bound_cursor(self):
        db = get_db_manager()
        for i in range(45):
            db.upsert_file(AudioFileRecord(path=str(self.root / f"metal {i}.wav"), filename=f"metal {i}.wav"), "default")
        with patch("core.audio_service.AudioService.probe", side_effect=AssertionError("Search decoded audio")):
            page = self.post("/search", {"library_id": "default", "query": "metal"})
            ids = {row["id"] for row in page["files"]}
            cursor = page["next_cursor"]
            self.post("/search", {"library_id": "default", "query": "other", "cursor": cursor}, 400)
            while page["next_cursor"]:
                page = self.post("/search", {"library_id": "default", "query": "metal", "cursor": page["next_cursor"],
                                            "workflow_id": page["workflow_id"]})
                self.assertFalse(ids.intersection(row["id"] for row in page["files"]))
                ids.update(row["id"] for row in page["files"])
        self.assertEqual(len(ids), 46)

    def test_preview_cache_budget_and_no_source_changes(self):
        job = self.preview()
        result_id = job["result"]["previews"][0]["result_id"]
        path = f"/api/v1/automation/media/{result_id}?workflow_id={self.workflow}"
        response = self.client.get(path, headers=self.headers)
        self.assertEqual(response.status_code, 200, response.text[:100])
        with wave.open(io.BytesIO(response.content)) as handle:
            self.assertEqual(handle.getnchannels(), 2)
            self.assertEqual(handle.getnframes(), 12000)
            self.assertEqual(handle.getsampwidth(), 2)
        cached = self.preview()
        self.assertEqual(cached["result"]["previews"][0]["result_id"], result_id)
        self.assertEqual(cached["usage"]["cache_hits"], 1)
        automation._write("UPDATE automation_workflows SET budget=.25 WHERE id=?", (self.workflow,))
        self.assertEqual(self.client.get(path, headers=self.headers).status_code, 409)
        self.assertEqual(self.source.read_bytes(), self.source_bytes)

    def test_unstarted_download_releases_reservation_and_lease(self):
        result_id = self.preview()["result"]["previews"][0]["result_id"]
        identity = automation.require_client(self.client_id)
        blocks, close = automation.get_service().audio_blocks(identity, self.workflow, result_id)
        close(); close(); blocks.close()
        row = automation._one("SELECT sent_seconds FROM automation_workflows WHERE id=?", (self.workflow,))
        self.assertEqual(row["sent_seconds"], 0)
        self.assertEqual(automation.get_service().leases, {})

    def test_expired_preview_does_not_leak_a_file_lease(self):
        result_id = self.preview()['result']['previews'][0]['result_id']
        identity = automation.require_client(self.client_id)
        worker = automation.get_service()
        artifact = worker.artifact(identity, result_id)
        Path(artifact['path']).unlink()
        with patch.object(worker, 'artifact', return_value=artifact):
            with self.assertRaises(automation.AutomationError) as caught:
                worker.audio_blocks(identity, self.workflow, result_id)
        self.assertEqual(caught.exception.payload['code'], 'artifact_expired')
        self.assertEqual(worker.leases, {})

    def test_render_export_idempotency_collision_and_source_validation(self):
        job = self.render()
        review = self.client.post('/api/v1/automation/admin/jobs/' + job['job_id'] + '/presentation', headers=self.desktop)
        self.assertEqual(review.status_code, 200, review.text)
        result = job["result"]
        directory = self.client.get("/api/v1/automation/context", headers=self.headers).json()["output_directories"][0]["id"]
        payload = {"workflow_id": self.workflow, "idempotency_key": "export-one", "result_id": result["result_id"],
                   "directory_id": directory, "name": "音效 日本語"}
        first = self.wait(self.post("/exports", payload, 202))
        same = self.wait(self.post("/exports", payload, 202))
        self.assertEqual(first["job_id"], same["job_id"])
        self.assertTrue(Path(first["result"]["path"]).is_file())
        with wave.open(first["result"]["path"]) as handle:
            self.assertEqual(handle.getsampwidth(), 3)
            self.assertEqual(handle.getnframes(), 24000)
        self.post("/exports", {**payload, "name": "different"}, 409)
        denied = self.wait(self.post("/exports", {**payload, "idempotency_key": "bad-dir", "directory_id": "a" * 32}, 202), expected="failed")
        self.assertEqual(denied['error']['code'], 'directory_forbidden')
        self.assertEqual(self.source.read_bytes(), self.source_bytes)
        with self.source.open("ab") as handle: handle.write(b"changed")
        failed = self.post("/previews", {"workflow_id": self.workflow, "clips": [{"asset_id": self.asset}]}, 202)
        end = time.monotonic() + 5
        while failed["state"] in {"pending", "running"} and time.monotonic() < end:
            time.sleep(.02)
            failed = self.client.get("/api/v1/automation/jobs/" + failed["job_id"], headers=self.headers).json()
        self.assertEqual(failed["error"]["code"], "source_changed")

    def test_cancel_render_and_clean_staging(self):
        entered, release = threading.Event(), threading.Event()
        original = automation.write_wave
        def held(*args, **kwargs):
            entered.set(); release.wait(5)
            return original(*args, **kwargs)
        with patch.object(automation, "write_wave", held):
            job = self.post("/renders", {"workflow_id": self.workflow, "idempotency_key": "cancel",
                            "tracks": [{"clips": [{"file_id": self.asset, "duration": .5}]}]}, 202)
            self.assertTrue(entered.wait(3))
            self.post(f"/jobs/{job['job_id']}/cancel", {})
            release.set()
            for _ in range(100):
                status = self.client.get("/api/v1/automation/jobs/" + job["job_id"], headers=self.headers).json()
                if status["state"] == "cancelled": break
                time.sleep(.02)
        self.assertEqual(status["state"], "cancelled", status)
        self.assertFalse(list((self.root / "data/cache/automation").glob("*")))

    def test_recover_interrupted_artifact_publication(self):
        root = self.root / "data/cache/automation"
        root.mkdir(parents=True, exist_ok=True)
        stage = root / (".soundbot-" + "b" * 32 + ".wav.part")
        target = root / ("c" * 32 + ".wav")
        target.write_bytes(b"interrupted render")
        automation._write("INSERT INTO render_files(path,state,target) VALUES(?,'automation',?)", (str(stage), str(target)))
        delivery.recover_managed_files()
        self.assertFalse(target.exists())
        self.assertIsNone(automation._one("SELECT * FROM render_files WHERE path=?", (str(stage),)))
        self.assertEqual(self.source.read_bytes(), self.source_bytes)

    def test_effect_contract_and_bounded_queues(self):
        context = self.client.get('/api/v1/automation/context', headers=self.headers).json()
        self.assertEqual(context['builtin_effect_parameters']['reverb']['mix'], [0, 100])
        worker = automation.get_service()
        for _ in range(10): self.assertTrue(worker.preview_slots.acquire(blocking=False))
        try:
            busy = self.post('/previews', {'workflow_id': self.workflow, 'clips': [{'asset_id': self.asset}]}, 429)
            self.assertTrue(busy['retryable'])
        finally:
            for _ in range(10): worker.preview_slots.release()
        job = self.wait(self.post('/renders', {'workflow_id': self.workflow, 'idempotency_key': 'fx-render', 'tracks': [
            {'clips': [{'file_id': self.asset, 'duration': .5}], 'effects': [
                {'kind': 'eq', 'bands': [{'shape': 'bell', 'frequency': 440, 'gain': -6, 'q': 1}]},
                {'kind': 'reverb', 'values': {'mix': 15, 'size': 30, 'damping': 50, 'width': 100}}]}]}, 202))
        self.assertGreater(job['result']['duration'], .5)
        entries = delivery.cleanup()['files']
        self.assertTrue(any(item['reason'] == '自动化试听与渲染缓存' for item in entries))
        self.assertEqual(self.source.read_bytes(), self.source_bytes)

    def test_reused_port_never_receives_client_credential(self):
        import httpx
        from core.automation_mcp import Bridge, BridgeError
        seen = []
        def wrong_app(request):
            seen.append(request)
            return httpx.Response(200, json={'instance_id': INSTANCE_ID, 'proof': 'a' * 64})
        factory = httpx.AsyncClient
        def local_client(**kwargs):
            return factory(**kwargs, transport=httpx.MockTransport(wrong_app))
        async def exercise():
            with patch('core.automation_mcp.discover', return_value=('http://127.0.0.1:12345/api/v1/automation',
                       'b' * 64, INSTANCE_ID, INSTANCE_SECRET)), patch('core.automation_mcp.httpx.AsyncClient', local_client):
                with self.assertRaises(BridgeError):
                    await Bridge(self.client_id).call('GET', '/context')
        asyncio.run(exercise())
        self.assertEqual(len(seen), 1)
        self.assertNotIn('authorization', seen[0].headers)

    def test_limits_plugin_rejection_and_changed_source_during_render(self):
        self.post("/previews", {"workflow_id": self.workflow,
                               "clips": [{"asset_id": self.asset, "duration": 31}]}, 422)
        self.post("/renders", {"workflow_id": self.workflow, "idempotency_key": "vst-rejected", "tracks": [
            {"clips": [{"file_id": self.asset, "duration": .5}], "effects": [{"kind": "vst3", "plugin_id": "arbitrary"}]}]}, 422)
        original = automation.write_wave
        def change_source(*args, **kwargs):
            result = original(*args, **kwargs)
            with self.source.open("ab") as handle: handle.write(b"changed during render")
            return result
        with patch.object(automation, "write_wave", change_source):
            job = self.post("/renders", {"workflow_id": self.workflow, "idempotency_key": "source-race", "tracks": [
                {"clips": [{"file_id": self.asset, "duration": .5}]}]}, 202)
            for _ in range(100):
                job = self.client.get("/api/v1/automation/jobs/" + job["job_id"], headers=self.headers).json()
                if job["state"] == "failed": break
                time.sleep(.02)
        self.assertEqual(job["error"]["code"], "source_changed")
        self.assertFalse(list((self.root / "data/cache/automation").glob("*")))

    def test_real_stdio_mcp_native_audio(self):
        import uvicorn
        from mcp import ClientSession, StdioServerParameters
        from mcp.client.stdio import stdio_client
        listener = socket.socket()
        listener.bind(("127.0.0.1", 0)); listener.listen()
        port = listener.getsockname()[1]
        server = uvicorn.Server(uvicorn.Config(main.app, lifespan="off", log_level="error"))
        thread = threading.Thread(target=server.run, kwargs={"sockets": [listener]}, daemon=True)
        thread.start()
        publish_instance(port, INSTANCE_ID, INSTANCE_SECRET)
        async def exercise():
            executable = os.environ.get("SOUNDBOT_TEST_MCP_EXECUTABLE")
            args = ([] if executable else [str(ROOT / "backend/main.py")]) + ["--mcp-stdio", "--client-id", self.client_id]
            params = StdioServerParameters(command=executable or sys.executable, args=args,
                                          env={**os.environ, "PYTHONDONTWRITEBYTECODE": "1"})
            async with stdio_client(params) as (read, write):
                async with ClientSession(read, write) as session:
                    await session.initialize()
                    tools = await session.list_tools()
                    self.assertEqual(len(tools.tools), 9)
                    context = await session.call_tool("get_context", {})
                    self.assertFalse(context.is_error, context)
                    reply = await session.call_tool("get_audio_previews", {"request": {"workflow_id": self.workflow,
                        "clips": [{"asset_id": self.asset, "duration": .2}]}})
                    self.assertFalse(reply.is_error, reply)
                    audio = [item for item in reply.content if item.type == "audio"]
                    self.assertEqual(len(audio), 1, reply)
                    with wave.open(io.BytesIO(base64.b64decode(audio[0].data))) as handle:
                        self.assertEqual(handle.getnframes(), 9600)
        try:
            asyncio.run(exercise())
        finally:
            server.should_exit = True
            thread.join(5)
            listener.close()


if __name__ == "__main__":
    unittest.main()
