"""Exercise the core library and host delivery without vector dependencies."""

from __future__ import annotations

import io
import asyncio
import json
import math
import os
import sqlite3
import struct
import sys
import tempfile
import time
import unittest
import wave
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Event
from unittest.mock import patch

import numpy as np
import httpx
from fastapi.testclient import TestClient

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "backend"))

import main
from core import catalog, delivery, editing, vst, wwise
from core.database import SCHEMA_VERSION, DatabaseManager, get_db_manager, reset_db_manager
from core.effects import EQBand, Effect
from core.media_api import ClipRequest, _stream


def audio_file(path: Path, frequency: int = 220) -> Path:
    with wave.open(str(path), "wb") as handle:
        handle.setparams((1, 2, 48000, 0, "NONE", "not compressed"))
        handle.writeframes(b"".join(
            struct.pack("<h", round(8000 * math.sin(2 * math.pi * frequency * frame / 48000)))
            for frame in range(48000)
        ))
    return path


def tagged_wave(path):
    from mutagen.id3 import APIC, TIT2, TPE1, TALB, TXXX
    from mutagen.wave import WAVE
    from PIL import Image

    audio_file(path, 440)
    bext = bytearray(602)
    bext[:11] = b"Room tone 1"
    bext[256:266] = b"Stage Crew"
    struct.pack_into("<QH", bext, 338, 96000, 2)
    struct.pack_into("<5h", bext, 412, -2300, 500, -100, 0x7fff, 0x7fff)
    ixml = b"<BWFXML><PROJECT>Studio</PROJECT><SCENE>14</SCENE><TAKE>2</TAKE></BWFXML>"
    cue = struct.pack("<III4sIII", 1, 7, 0, b"data", 0, 0, 24000)
    original = path.read_bytes()
    payload = original[8:]
    for name, data in [(b"bext", bext), (b"iXML", ixml), (b"cue ", cue)]:
        payload += name + struct.pack("<I", len(data)) + data + (b"\0" if len(data) % 2 else b"")
    path.write_bytes(b"RIFF" + struct.pack("<I", len(payload)) + payload)
    audio = WAVE(path)
    audio.add_tags()
    audio.tags.add(TIT2(encoding=3, text=["Room tone"]))
    audio.tags.add(TPE1(encoding=3, text=["Field Unit"]))
    audio.tags.add(TALB(encoding=3, text=["Studio Sessions"]))
    audio.tags.add(TXXX(encoding=3, desc="MICROPHONE", text=["Stereo pair"]))
    for role, name, size, color in [
        (4, "Back artwork", (80, 80), "#9e483a"), (3, "Front artwork", (1250, 900), "#336a58")
    ]:
        cover = io.BytesIO()
        Image.new("RGB", size, color).save(cover, "WEBP")
        audio.tags.add(APIC(encoding=3, mime="image/webp", type=role, desc=name, data=cover.getvalue()))
    audio.save()
    return path


class CoreDeliveryTests(unittest.TestCase):
    def test_interrupted_audio_response_closes_decoder_blocks(self):
        for primed in (False, True):
            with self.subTest(primed=primed):
                closed = []

                def samples():
                    try:
                        yield np.zeros((4, 1), dtype=np.float32)
                        yield np.zeros((4, 1), dtype=np.float32)
                    finally:
                        closed.append(True)

                blocks = samples()
                if primed:
                    next(blocks)

                def pending():
                    yield from blocks

                response = _stream(pending() if primed else blocks, 48000, 1, 8, owned_blocks=blocks)

                async def disconnected(message):
                    if primed or len(message.get("body", b"")) == 8:
                        raise OSError("test disconnect")

                with self.assertRaises(OSError):
                    asyncio.run(response.stream_response(disconnected))
                self.assertEqual(closed, [True])

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.environment = patch.dict(os.environ, {
            "SOUNDBOT_USER_DATA_DIR": str(self.root / "data"),
            "SOUNDBOT_IPC_TOKEN": "test-desktop",
        })
        self.environment.start()
        self.addCleanup(self.environment.stop)
        reset_db_manager()
        self.client = TestClient(main.app)
        self.client.__enter__()
        self.addCleanup(self.client.__exit__, None, None, None)
        self.headers = {"X-SoundBot-IPC": "test-desktop"}

    def import_folder(self, directory):
        response = self.client.post("/api/v1/projects/default/imports", json={"folder_path": str(directory)})
        self.assertEqual(response.status_code, 200, response.text)
        return self.client.get(f"/api/v1/jobs/{response.json()['job_id']}").json()

    def items(self, **params):
        response = self.client.get("/api/v1/projects/default/catalog", params=params)
        self.assertEqual(response.status_code, 200, response.text)
        return response.json()

    def test_catalog_reads_keep_health_responsive_while_database_is_locked(self):
        source = audio_file(self.root / "Footstep.wav")
        self.import_folder(self.root)
        file_id = self.items()["files"][0]["id"]
        db_path = get_db_manager().db_path

        async def check_reads():
            transport = httpx.ASGITransport(app=main.app)
            async with httpx.AsyncClient(transport=transport, base_url="http://test") as client:
                endpoints = [
                    ("GET", "/api/v1/projects/default/catalog?q=footstep", None),
                    ("GET", "/api/v1/projects/default/catalog/folders", None),
                    ("GET", "/api/v1/projects/default/catalog/facets", None),
                    ("GET", "/api/v1/projects/default/sources", None),
                    ("GET", "/api/v1/projects/default/jobs", None),
                    ("GET", "/api/v1/projects/default/index/status", None),
                    ("GET", "/api/v1/projects", None),
                    ("GET", "/api/v1/db/stats", None),
                    ("POST", "/api/v1/search", {"query": "footstep", "project_id": "default"}),
                    ("GET", f"/api/v1/files/{file_id}/waveform?project_id=default", None),
                ]
                for method, path, body in endpoints:
                    with self.subTest(path=path), ThreadPoolExecutor(max_workers=1) as pool:
                        locked, release = Event(), Event()

                        def hold_writer():
                            connection = sqlite3.connect(db_path)
                            try:
                                connection.execute("BEGIN EXCLUSIVE")
                                locked.set()
                                release.wait(0.5)
                            finally:
                                connection.rollback()
                                connection.close()

                        writer = pool.submit(hold_writer)
                        self.assertTrue(await asyncio.to_thread(locked.wait, 2))
                        started = time.perf_counter()
                        pending = asyncio.create_task(client.request(method, path, json=body))
                        try:
                            await asyncio.sleep(0.02)
                            health = await client.get("/api/v1/health")
                            elapsed = time.perf_counter() - started
                        finally:
                            release.set()
                            response = await pending
                            writer.result(timeout=2)
                        self.assertEqual(response.status_code, 200, response.text)
                        self.assertEqual(health.status_code, 200)
                        self.assertLess(elapsed, 0.3, f"{path} blocked the event loop for {elapsed:.3f}s")

        asyncio.run(check_reads())

    def test_thumbnail_and_editor_share_decode_but_keep_their_payloads(self):
        from core.audio_service import get_audio_service

        source = audio_file(self.root / "shared-preview.wav")
        self.import_folder(self.root)
        service = get_audio_service()
        real_waveform = service.waveform

        def decode(path):
            time.sleep(0.05)
            return real_waveform(path)

        async def load_both():
            return await asyncio.gather(
                main._waveform_payload(str(source), "default", background=True),
                main._waveform_payload(str(source), "default"),
            )

        with patch.object(service, "waveform", side_effect=decode) as waveform:
            thumbnail, editor = asyncio.run(load_both())
        self.assertEqual(waveform.call_count, 1)
        thumbnail["peaks"] = thumbnail["peaks"][::8]
        self.assertEqual(len(editor["peaks"]), 2000)

    def test_remove_last_library_keeps_sources_and_stays_empty_after_reopen(self):
        source = audio_file(self.root / "source.wav")
        self.client.post("/api/v1/projects/default/imports", json={"file_paths": [str(source)]}).raise_for_status()
        file_id = self.items()["files"][0]["id"]
        self.client.delete("/api/v1/projects/default").raise_for_status()
        self.assertEqual(self.client.get("/api/v1/projects").json()["projects"], [])
        self.assertEqual(self.client.get(f"/api/v1/files/{file_id}/source?project_id=default").status_code, 404)
        self.assertTrue(source.is_file())
        reset_db_manager()
        self.assertEqual(get_db_manager().get_all_projects(), [])
        created = self.client.post("/api/v1/projects", json={"name": "New library"}).json()["project_id"]
        self.assertEqual(self.client.get(f"/api/v1/projects/{created}").json()["file_count"], 0)
        self.client.post(f"/api/v1/projects/{created}/imports", json={"file_paths": [str(source)]}).raise_for_status()
        self.assertEqual(self.client.get(f"/api/v1/projects/{created}/catalog").json()["total"], 1)

    def test_remove_source_keeps_originals_and_other_imports(self):
        folder = self.root / "source"
        child = folder / "nested"
        child.mkdir(parents=True)
        removable = audio_file(folder / "remove.wav")
        separate = audio_file(folder / "direct.wav")
        shared = audio_file(child / "shared.wav")
        parent_job = self.import_folder(folder)
        child_job = self.import_folder(child)
        self.client.post("/api/v1/projects/default/imports", json={"file_paths": [str(separate)]}).raise_for_status()
        prior = {item["filename"]: item["id"] for item in self.items()["files"]}
        source_id = parent_job["source_id"]
        other = self.client.post("/api/v1/projects", json={"name": "Other"}).json()["project_id"]
        self.client.post(f"/api/v1/projects/{other}/imports", json={"folder_path": str(folder)}).raise_for_status()
        self.assertEqual(self.client.delete(f"/api/v1/projects/{other}/sources/{source_id}").status_code, 404)
        removed = self.client.delete(f"/api/v1/projects/default/sources/{source_id}").raise_for_status().json()
        self.assertEqual(removed, {"removed": 1})
        self.assertEqual(self.items(q="remove")["total"], 0)
        self.assertEqual({item["filename"]: item["id"] for item in self.items()["files"]},
                         {name: prior[name] for name in (separate.name, shared.name)})
        self.assertEqual(self.client.get(f"/api/v1/projects/{other}/catalog").json()["total"], 3)
        self.assertEqual([row["id"] for row in catalog.sources(get_db_manager(), "default")], [child_job["source_id"]])
        self.assertEqual(self.client.get(f"/api/v1/jobs/{parent_job['id']}").status_code, 404)
        self.assertTrue(all(path.is_file() for path in (removable, separate, shared)))
        self.assertEqual(self.import_folder(folder)["stage"], "done")
        self.assertEqual(self.items()["total"], 3)

    def test_remove_nested_catalog_folder_keeps_other_paths_and_disk_sources(self):
        root = self.root / "Library"
        folder = root / "Sound % 龙头"
        neighbor = root / "Sound % 龙头 2"
        folder.mkdir(parents=True)
        neighbor.mkdir()
        removed = audio_file(folder / "tone.wav")
        kept = audio_file(neighbor / "tone.wav")
        self.import_folder(root)
        path = "/api/v1/projects/default/catalog/remove-folder"
        self.assertEqual(self.client.post(path, json={"path": "relative"}).status_code, 400)
        self.assertEqual(self.client.post(path, json={"path": str(folder)}).raise_for_status().json(), {"removed": 1})
        newly_added = audio_file(folder / "new-after-removal.wav")
        self.import_folder(root)
        self.assertEqual([Path(file["path"]) for file in self.items()["files"]], [kept.resolve()])
        self.assertTrue(removed.is_file())
        self.client.post("/api/v1/projects/default/imports", json={"file_paths": [str(removed)]}).raise_for_status()
        self.assertEqual(self.items()["total"], 2)
        self.import_folder(folder)
        self.assertEqual({Path(file["path"]).resolve() for file in self.items()["files"]},
                         {kept.resolve(), removed.resolve(), newly_added.resolve()})

    def test_overlapping_sources_can_be_detached_or_excluded_as_a_subtree(self):
        parent = self.root / "Total"
        child = parent / "Extra"
        child.mkdir(parents=True)
        shared = audio_file(child / "shared.wav")
        kept = audio_file(parent / "neighbor.wav")
        prefix = "/api/v1/projects/default"
        parent_job = self.import_folder(parent)
        child_job = self.import_folder(child)
        original_ids = {item["filename"]: item["id"] for item in self.items()["files"]}

        self.assertEqual(len(self.client.get(prefix + "/catalog/folders").json()), 2)
        self.client.delete(prefix + "/sources/" + child_job["source_id"]).raise_for_status()
        self.assertEqual([row["id"] for row in self.client.get(prefix + "/catalog/folders").json()],
                         [parent_job["source_id"]])
        self.assertEqual({item["filename"]: item["id"] for item in self.items()["files"]}, original_ids)

        loose = audio_file(child / "individually-added.wav")
        self.client.post(prefix + "/imports", json={"file_paths": [str(loose)]}).raise_for_status()
        self.assertEqual(len(self.client.get(prefix + "/catalog/folders").json()), 1)
        self.import_folder(child)
        self.assertEqual(self.client.post(prefix + "/catalog/remove-folder", json={"path": str(child)})
                         .raise_for_status().json(), {"removed": 2})
        self.assertEqual([row["id"] for row in self.client.get(prefix + "/catalog/folders").json()],
                         [parent_job["source_id"]])
        self.assertEqual(self.client.get(prefix + "/catalog/folders", params={"folder": str(parent)}).json(), [])
        self.import_folder(parent)
        self.assertEqual([item["id"] for item in self.items()["files"]], [original_ids[kept.name]])
        self.assertTrue(shared.is_file())
        self.assertTrue(loose.is_file())

    def test_removing_source_blocks_in_flight_batch(self):
        folder = self.root / "source"
        folder.mkdir()
        source = audio_file(folder / "tone.wav")
        db = get_db_manager()
        job_id = catalog.create_import(db, "default", root=str(folder))
        source_id = catalog.import_status(db, job_id)["source_id"]
        probing, resume = Event(), Event()
        real_probe = catalog._probe

        def wait_to_probe(item):
            probing.set()
            if not resume.wait(10):
                raise TimeoutError("Timed out waiting for source removal")
            return real_probe(item)

        with patch.object(catalog, "_probe", side_effect=wait_to_probe), ThreadPoolExecutor(1) as worker:
            future = worker.submit(catalog.run_import, db, job_id)
            try:
                self.assertTrue(probing.wait(10))
                self.client.delete(f"/api/v1/projects/default/sources/{source_id}").raise_for_status()
            finally:
                resume.set()
            future.result(timeout=10)
        self.assertEqual(self.items()["total"], 0)
        self.assertIsNone(catalog.import_status(db, job_id))
        self.assertTrue(source.is_file())

    def test_excluding_folder_while_parent_scan_probes_an_unseen_file(self):
        parent = self.root / "Parent"
        child = parent / "Child"
        child.mkdir(parents=True)
        source = audio_file(child / "not-yet-indexed.wav")
        db = get_db_manager()
        job_id = catalog.create_import(db, "default", root=str(parent))
        probing, resume = Event(), Event()
        real_probe = catalog._probe

        def wait_to_probe(item):
            probing.set()
            if not resume.wait(10):
                raise TimeoutError("Timed out waiting for folder exclusion")
            return real_probe(item)

        with patch.object(catalog, "_probe", side_effect=wait_to_probe), ThreadPoolExecutor(1) as worker:
            future = worker.submit(catalog.run_import, db, job_id)
            try:
                self.assertTrue(probing.wait(10))
                response = self.client.post("/api/v1/projects/default/catalog/remove-folder", json={"path": str(child)})
                response.raise_for_status()
            finally:
                resume.set()
            future.result(timeout=10)
        self.assertEqual(self.items()["total"], 0)
        self.assertTrue(source.is_file())

    def test_folder_dismissal_rechecks_shared_sources_before_removing_import(self):
        parent = self.root / "source"
        child = parent / "shared"
        child.mkdir(parents=True)
        path = audio_file(child / "tone.wav")
        before = delivery.sha256(path)
        self.import_folder(parent)
        endpoint = "/api/v1/projects/default/catalog/dismiss-folder"
        self.assertFalse(self.client.post(endpoint, json={"path": str(child)}).raise_for_status().json()["shared"])
        child_job = self.import_folder(child)
        first_id = self.items()["files"][0]["id"]
        request = {"path": str(child), "remove_import": True}
        self.assertEqual(self.client.post(endpoint, json=request).raise_for_status().json(),
                         {"shared": True, "removed": 0})
        self.assertEqual(self.items(q="tone")["files"][0]["id"], first_id)
        self.assertEqual(len(catalog.sources(get_db_manager(), "default")), 2)
        self.client.delete(f"/api/v1/projects/default/sources/{child_job['source_id']}").raise_for_status()
        self.assertEqual(self.client.post(endpoint, json=request).raise_for_status().json(),
                         {"shared": False, "removed": 1})
        self.import_folder(parent)
        self.assertEqual(self.items()["total"], 0)
        self.assertEqual(delivery.sha256(path), before)

    def test_library_maintenance_refreshes_metadata_and_rebuilds_only_its_index(self):
        folder = self.root / "source"
        folder.mkdir()
        live = audio_file(folder / "impact.wav")
        missing = audio_file(folder / "missing.wav")
        self.import_folder(folder)
        original = {item["filename"]: item for item in self.items()["files"]}
        audio_hash = delivery.sha256(live)
        other = self.client.post("/api/v1/projects", json={"name": "Other"}).json()["project_id"]
        self.client.post(f"/api/v1/projects/{other}/imports", json={"file_paths": [str(live)]}).raise_for_status()
        missing.unlink()
        with get_db_manager().get_cursor() as cur:
            cur.execute("UPDATE files SET sample_rate=1234,user_title='Mine' WHERE project_id='default' AND filename=?",
                        (live.name,))
        root = "/api/v1/projects/default"
        job = self.client.post(root + "/catalog/refresh-metadata").raise_for_status().json()["job_id"]
        status = self.client.get(f"/api/v1/jobs/{job}").raise_for_status().json()
        self.assertEqual((status["state"], status["stage"], status["processed"]), ("completed", "partial", 2))
        self.assertEqual(len(status["failed_items"]), 1)
        refreshed = {item["filename"]: item for item in self.items()["files"]}
        self.assertEqual(refreshed[live.name]["sample_rate"], original[live.name]["sample_rate"])
        self.assertEqual(refreshed[live.name]["title"], "Mine")
        self.assertEqual(refreshed[missing.name]["id"], original[missing.name]["id"])
        self.assertEqual(delivery.sha256(live), audio_hash)
        with get_db_manager().get_cursor() as cur:
            cur.execute("DELETE FROM library_search")
        self.assertEqual(self.client.get(root + "/index/status").json()["keyword"]["indexed"], 0)
        self.client.post(root + "/index/rebuild").raise_for_status()
        self.assertEqual(self.client.get(root + "/index/status").json()["keyword"]["indexed"], 2)
        self.assertEqual(self.client.get(f"/api/v1/projects/{other}/index/status").json()["keyword"]["indexed"], 0)

    def test_active_jobs_and_ranged_native_source(self):
        source = audio_file(self.root / "source.wav")
        job_id = catalog.create_import(get_db_manager(), "default", paths=[str(source)])
        (job,) = self.client.get("/api/v1/jobs/active").json()
        self.assertEqual((job["id"], job["state"], job["expected"], job["processed"]), (job_id, "pending", 1, 0))
        catalog.run_import(get_db_manager(), job_id)
        self.assertEqual(self.client.get("/api/v1/jobs/active").json(), [])
        file_id = self.items()["files"][0]["id"]
        with patch.dict(os.environ, {"SOUNDBOT_REQUIRE_DESKTOP_TOKEN": "1"}):
            route = f"/api/v1/files/{file_id}/source?project_id=default"
            self.assertEqual(self.client.get(route).status_code, 403)
            response = self.client.get(route, headers={**self.headers, "Origin": "null", "Range": "bytes=0-11"})
        self.assertEqual(response.status_code, 206, response.text)
        self.assertEqual(response.headers["access-control-allow-origin"], "null")
        self.assertEqual(response.content, source.read_bytes()[:12])

    def test_overlap_crossfade_matches_full_mix_when_seeking(self):
        import numpy as np

        def read_region(path, offset, frames, rate, channels):
            yield np.full((frames, channels), 0.2 if path.name == "a.wav" else 0.6, dtype=np.float32)

        rate = 8000
        clips = (editing.Clip(Path("a.wav"), 0, 1), editing.Clip(Path("b.wav"), 0.5, 1))
        with patch.object(editing, "read_region", read_region):
            track = editing.Track(clips, auto_crossfade=True)
            whole = np.concatenate(list(editing.mix([track], rate, 1, 1.5)))[:, 0]
            sought = np.concatenate(list(editing.mix([track], rate, 1, 1.5, start=0.75)))[:, 0]
            unblended = np.concatenate(list(editing.mix([editing.Track(clips)], rate, 1, 1.5)))[:, 0]
        self.assertAlmostEqual(float(whole[4000]), 0.2, places=5)
        self.assertAlmostEqual(float(whole[7999]), 0.6, places=5)
        self.assertAlmostEqual(float(whole[6000]), 0.4, places=3)
        self.assertAlmostEqual(float(unblended[6000]), 0.8, places=5)
        np.testing.assert_allclose(sought, whole[6000:])

    def test_timeline_curves_and_pan_match_when_seeking(self):
        import numpy as np

        def read_region(path, offset, frames, rate, channels):
            yield np.full((frames, channels), 0.2 if path.name == "a.wav" else 0.4, dtype=np.float32)

        rate = 8000
        fade = editing.Clip(Path("a.wav"), 0, 2, fade_in=1, fade_out=1,
                            fade_in_curve="ease_in", fade_out_curve="ease_out",
                            pan=((0, -1), (0.5, 0), (1, 1)))
        with patch.object(editing, "read_region", read_region):
            track = editing.Track((fade,), channels=1)
            whole = np.concatenate(list(editing.mix([track], rate, 2, 2)))
            sought = np.concatenate(list(editing.mix([track], rate, 2, 2, start=1.05)))
            mono = np.concatenate(list(editing.mix([track], rate, 1, 2)))
            clips = (editing.Clip(Path("a.wav"), 0, 1), editing.Clip(Path("b.wav"), 0.5, 1))
            overlap = {}
            for shape in ("linear", "equal_power", "ease_in", "ease_out", "smooth"):
                pair = editing.Track(clips, auto_crossfade=True, crossfade_curve=shape)
                overlap[shape] = np.concatenate(list(editing.mix([pair], rate, 1, 1.5)))[:, 0]
        np.testing.assert_allclose(sought, whole[8400:])
        self.assertAlmostEqual(float(mono[4000, 0]), 0.05, places=5)
        self.assertAlmostEqual(float(mono[12000, 0]), 0.15, places=4)
        self.assertGreater(whole[4000, 0], whole[4000, 1])
        self.assertGreater(whole[12000, 1], whole[12000, 0])
        self.assertGreater(overlap["equal_power"][6000], overlap["linear"][6000])
        self.assertLess(overlap["ease_in"][6000], overlap["ease_out"][6000])
        self.assertLess(overlap["smooth"][5000], overlap["linear"][5000])
        reversed_clips = tuple(reversed(clips))
        track = editing.Track(reversed_clips, auto_crossfade=True,
                              crossfade_overrides=((1, 0, "off"),))
        with patch.object(editing, "read_region", read_region):
            off = np.concatenate(list(editing.mix([track], rate, 1, 1.5)))[:, 0]
        self.assertAlmostEqual(float(off[6000]), 0.6, places=5)
        with self.assertRaises(ValueError):
            ClipRequest(duration=1, pan=[(0.5, 0), (0.5, 1)])

    def test_installed_vst_discovery_never_loads_code(self):
        base = self.root / "standard"
        bundle = base / "Vendor" / "Room.vst3"
        binary = bundle / "Contents" / "x86_64-win" / "Room.vst3"
        binary.parent.mkdir(parents=True)
        binary.touch()
        (bundle / "Contents" / "MacOS").mkdir()
        resources = bundle / "Contents" / "Resources"
        resources.mkdir()
        (resources / "moduleinfo.json").write_text("""{
          "Factory Info": {"Vendor": "Fixture Audio",},
          "Classes": [
            // A single package can contain an insert and a virtual instrument.
            {"Name": "Room", "Category": "Audio Module Class", "Sub Categories": ["Fx", "Reverb",],},
            {"Name": "Tape", "Category": "Audio Module Class", "Sub Categories": "Fx|Distortion"},
            {"Name": "RoomSynth", "Category": "Audio Module Class", "Sub Categories": ["Instrument", "Synth"]},
            {"Name": "Controller", "Category": "Component Controller Class"},
          ],
        }""", encoding="utf-8")
        sampler = base / "Kontakt 8.vst3"
        sampler_binary = sampler / "Contents/x86_64-win/Kontakt 8.vst3"
        sampler_binary.parent.mkdir(parents=True)
        sampler_binary.touch()
        (sampler / "Contents/MacOS").mkdir()
        candidate = "Not a plug-in.txt"
        (base / candidate).touch()
        with patch.object(vst, "_plugin_roots", return_value=(base, base)), \
                patch.object(vst.plugin_catalog, "_audio_units", return_value=()), \
                patch.object(vst, "available", return_value=True), patch.object(vst, "register") as register:
            catalog = self.client.get("/api/v1/effects/plugins").raise_for_status().json()
            plugin, tape = catalog["plugins"]
            self.assertEqual(plugin["name"], "Room")
            self.assertEqual(plugin["kind"], "effect")
            self.assertEqual(plugin["vendor"], "Fixture Audio")
            self.assertEqual(plugin["types"], ["reverb"])
            self.assertNotEqual(plugin["id"], tape["id"])
            self.assertEqual({item["name"]: item["kind"] for item in catalog["excluded"]},
                             {"Kontakt 8": "sampler", "RoomSynth": "synth"})
            url = f"/api/v1/effects/plugins/{plugin['id']}/load"
            self.assertEqual(self.client.post(url).status_code, 403)
            register.assert_not_called()
            register.return_value = {"id": "registered", "name": "Room", "parameters": []}
            self.assertEqual(self.client.post(url, headers=self.headers).raise_for_status().json()["id"], "registered")
            register.assert_called_once()
            self.assertEqual(register.call_args.args, (bundle.resolve(),))
            self.assertEqual(register.call_args.kwargs["candidate"].class_name, "Room")
            self.assertEqual(self.client.post("/api/v1/effects/plugins/invalid/load", headers=self.headers).status_code, 422)
            register.side_effect = vst._NonEffect("sampler")
            failed = self.client.post(f"/api/v1/effects/plugins/{tape['id']}/load", headers=self.headers)
            self.assertEqual(failed.status_code, 422)
            updated = vst.discover()
            self.assertEqual([item["name"] for item in updated["plugins"]], ["Room"])
            self.assertIn({"name": "Tape", "vendor": "Fixture Audio", "kind": "sampler"}, updated["excluded"])

    def test_mac_catalog_uses_audio_unit_metadata_without_loading_it(self):
        import plistlib

        root = self.root / "VST3"
        vst3 = root / "Dub Delay.vst3"
        component = self.root / "Dub Delay.component"
        bundle_id = "com.Fixture.DubDelay"
        (vst3 / "Contents/MacOS").mkdir(parents=True)
        (vst3 / "Contents/x86_64-win").mkdir()
        (vst3 / "Contents/x86_64-win/Dub Delay.vst3").touch()
        (component / "Contents/MacOS").mkdir(parents=True)
        (vst3 / "Contents/Info.plist").write_bytes(plistlib.dumps({"CFBundleIdentifier": bundle_id}))
        (component / "Contents/Info.plist").write_bytes(plistlib.dumps({
            "CFBundleIdentifier": bundle_id,
            "AudioComponents": [{"name": "Fixture Audio: Dub Delay", "type": "aufx", "tags": ["Delay"]}],
        }))
        with patch.object(vst.sys, "platform", "darwin"), \
                patch.object(vst, "_plugin_roots", return_value=(root,)), \
                patch.object(vst.plugin_catalog, "_audio_units", return_value=(component.resolve(),)), \
                patch.object(vst, "_host") as host:
            only, = vst.discover()["plugins"]
            self.assertEqual((only["kind"], only["vendor"], only["types"]), ("effect", "Fixture Audio", ("delay",)))
            self.assertEqual(vst._candidate(only["id"]).path, vst3.resolve())
            host.assert_not_called()

    def test_registration_keeps_legacy_effect_id_and_supports_multiple_classes(self):
        bundle = self.root / "Effects.vst3"
        legacy_id = "a" * 32
        with vst.get_db_manager().get_cursor() as cursor:
            vst.initialize(cursor)
            cursor.execute("INSERT INTO vst_plugins VALUES(?,?,?,?)", (legacy_id, str(bundle), "Room", "[]"))
        room = vst._save_plugin(bundle, {"name": "Room", "parameters": [], "types": ["reverb"]})
        tape = vst._save_plugin(bundle, {"name": "Tape", "parameters": [], "types": ["distortion"]})
        self.assertEqual(room["id"], legacy_id)
        self.assertNotEqual(room["id"], tape["id"])
        self.assertEqual(vst._registered_plugin(room["id"]), (str(bundle), "Room"))
        self.assertEqual(vst._registered_plugin(tape["id"]), (str(bundle), "Tape"))

    def test_native_editor_state_is_bound_to_registered_plugin(self):
        from contextlib import contextmanager
        from unittest.mock import Mock

        plugin_id = "a" * 32
        state = vst._encode_state(plugin_id, b"old state")
        with self.assertRaises(ValueError):
            vst._decode_state("b" * 32, state)
        with self.assertRaises(ValueError):
            vst._decode_state(plugin_id, state[:-1] + "!")

        connection = Mock()
        connection.poll.return_value = True
        connection.recv_bytes.return_value = b"Snew state"

        @contextmanager
        def host(path, *, values, state, editor, dark, owner, effect_name):
            self.assertEqual(path, "fixture.vst3")
            self.assertIsNone(values)
            self.assertEqual(state, b"old state")
            self.assertTrue(editor)
            self.assertEqual(owner, {"handle": "123456", "pid": 123})
            self.assertEqual(effect_name, "Fixture")
            yield connection, {}

        route = f"/api/v1/effects/plugins/{plugin_id}/edit"
        self.assertEqual(self.client.post(route, json={"state": state}).status_code, 403)
        with patch.object(vst, "_registered_plugin", return_value=("fixture.vst3", "Fixture")), \
                patch.object(vst, "_host", host):
            result = self.client.post(route, headers=self.headers, json={
                "state": state, "owner": {"handle": "123456", "pid": 123}
            }).raise_for_status().json()
        self.assertTrue(result["changed"])
        self.assertEqual(vst._decode_state(plugin_id, result["state"]), b"new state")

    def test_preview_bypasses_failed_vst_without_losing_pending_audio(self):
        dry = [np.full((12, 1), amplitude, np.float32) for amplitude in (0.1, 0.2, 0.3)]
        warnings = []

        def failed(blocks, *_args):
            yield next(blocks)[:5] * 2
            next(blocks)
            raise ValueError("invalid plug-in samples")

        with patch.object(vst, "_process", failed):
            rendered = list(vst.process(iter(dry), 48000, 1, "plugin", {},
                                        on_error=lambda *message: warnings.append(message)))
            with self.assertRaisesRegex(ValueError, "invalid plug-in samples"):
                list(vst.process(iter(dry), 48000, 1, "plugin", {}))
        expected = np.concatenate(dry)
        expected[:5] *= 2
        np.testing.assert_array_equal(np.concatenate(rendered), expected)
        self.assertEqual(warnings, [("plugin", "invalid plug-in samples")])

    def test_vst_latency_compensation_preserves_tiny_stereo_block_boundaries(self):
        source = np.arange(28, dtype=np.float32).reshape(14, 2)
        latency = 5
        pending = np.empty((0, 2), dtype=np.float32)

        def render(block):
            nonlocal pending
            self.assertGreaterEqual(len(block), 3)
            pending = np.concatenate((pending, block))
            count = max(0, len(pending) - latency)
            output, pending = pending[:count], pending[count:]
            return output

        blocks = (source[:1], source[1:3], source[3:13], source[13:])
        result = np.concatenate(list(vst._render_blocks(iter(blocks), 2, render)))
        np.testing.assert_array_equal(result, source)

    def test_fixed_rate_vst_preserves_delivery_rate_and_frame_count(self):
        from pedalboard import ExternalPluginReloadType

        class StereoEffect:
            _reload_type = ExternalPluginReloadType.ClearsAudioOnReset

            def reset(self):
                pass

            def process(self, audio, rate, **_):
                self.calls.append((rate, audio.shape[0]))
                return audio * 0.5

        plugin = StereoEffect()
        plugin.calls = []
        with patch.object(vst, "_freq_echo_on_mac", return_value=True):
            dsp = vst._PluginAudio(plugin)
        for rate, channels in [(44100, 1), (48000, 2), (96000, 2)]:
            with self.subTest(rate=rate, channels=channels):
                dsp.begin(rate, channels, {})
                source = np.full((3001, channels), 0.25, dtype=np.float32)
                blocks = (source[:1024], source[1024:2048], source[2048:3000], source[3000:])
                rendered = np.concatenate(list(vst._render_blocks(iter(blocks), channels, dsp.render)))
                self.assertEqual(rendered.shape, source.shape)
                np.testing.assert_allclose(rendered[100:-100], 0.125, atol=0.001)
        self.assertEqual(set(plugin.calls), {(48000, 2)})

    def test_library_master_effects_and_track_effects_use_different_buses(self):
        first = audio_file(self.root / "sine.wav")
        clips = (editing.Clip(first, 0, 1),)
        effect = Effect("eq", {}, bands=(EQBand("low_cut", 800, 0, 0.707, True),))
        plain = editing.Track(clips)
        filtered = editing.Track(clips, effects=(effect,))

        def render(tracks, **options):
            return np.concatenate(list(editing.mix(tracks, 48000, 1, 1, **options)))

        dry = render([plain])
        wet = render([filtered])
        np.testing.assert_allclose(render([plain, filtered]), dry + wet, atol=1e-6)
        np.testing.assert_allclose(render([plain, plain], master_effects=(effect,)), wet * 2, atol=1e-6)

        def readonly_output(blocks, *_args, **_kwargs):
            for block in blocks:
                yield np.frombuffer(block.tobytes(), dtype=np.float32).reshape(block.shape)

        with patch.object(vst, "process", readonly_output):
            np.testing.assert_array_equal(render([plain], master_effects=(Effect("vst3", {}, "id"),)), dry)

    def test_import_metadata_fts_rescan_and_exclusion(self):
        folder = self.root / "input"
        folder.mkdir()
        first = audio_file(folder / "DOORWood_木门关闭.wav")
        audio_file(folder / "DOORWood_DoorSlam.wav")
        job = self.import_folder(folder)
        self.assertEqual((job["state"], job["imported"]), ("completed", 2))
        page = self.items(q="DOORWood", limit=1)
        self.assertEqual(page["total"], 2)
        following = self.items(q="DOORWood", limit=1, cursor=json.dumps(page["next_cursor"]))
        self.assertNotEqual(page["files"][0]["id"], following["files"][0]["id"])
        selected = self.items(q="木门")["files"][0]
        self.assertEqual(selected["path"], str(first.resolve()))
        self.assertIsNone(selected["waveform_fingerprint"])
        update = self.client.post("/api/v1/projects/default/catalog/update", json={
            "ids": [selected["id"]], "action": "tags", "value": ["走廊"]
        })
        self.assertEqual(update.status_code, 200, update.text)
        self.assertEqual(self.items(q="走廊")["files"][0]["id"], selected["id"])
        job = self.import_folder(folder)
        self.assertEqual((job["imported"], job["unchanged"]), (0, 2))
        self.client.post("/api/v1/projects/default/catalog/update", json={
            "ids": [selected["id"]], "action": "remove"
        }).raise_for_status()
        self.import_folder(folder)
        self.assertEqual(self.items()["total"], 1)
        self.assertTrue(first.is_file())
        self.assertFalse({"torch", "chromadb", "transformers"} & sys.modules.keys())

    def test_assistant_keyword_query_uses_catalog_pagination_without_a_workbook(self):
        folder = self.root / "input"
        folder.mkdir()
        source = audio_file(folder / "Footstep_000.wav")
        contents = source.read_bytes()
        for index in range(1, 131):
            (folder / f"Footstep_{index:03d}.wav").write_bytes(contents)
        (folder / "Explosion_001.wav").write_bytes(contents)
        self.import_folder(folder)

        from core.ai_chat_service import get_ai_chat_service

        assistant = get_ai_chat_service("default")
        with patch.object(assistant, "_llm_client") as llm:
            llm.is_available = False
            response = self.client.post("/api/v1/ai/chat", json={
                "message": "腳步聲", "project_id": "default", "catalog_view": True, "top_k": 20,
            }).raise_for_status()
        events = [json.loads(line[6:]) for line in response.text.splitlines() if line.startswith("data: {")]
        self.assertEqual(events[-1], {"type": "catalog_query", "query": "腳步聲", "project_id": "default"})

        first = self.items(q=events[-1]["query"], limit=120)
        self.assertEqual(first["total"], 131)
        self.assertEqual(len(first["files"]), 120)
        second = self.items(q=events[-1]["query"], limit=120, cursor=json.dumps(first["next_cursor"]))
        self.assertEqual(len(second["files"]), 11)
        self.assertIsNone(second["next_cursor"])
        self.assertEqual(len({item["id"] for item in first["files"] + second["files"]}), 131)
        self.assertEqual(self.items(q="脚步声")["total"], 131)
        self.assertEqual(self.items(q="爆炸")["files"][0]["filename"], "Explosion_001.wav")

    def test_loose_assets_share_one_directory_and_can_join_and_leave_groups(self):
        assets = [str(audio_file(self.root / name)) for name in ("one.wav", "two.wav")]
        self.client.post("/api/v1/projects/default/imports", json={"file_paths": assets}).raise_for_status()
        directories = self.client.get("/api/v1/projects/default/catalog/folders").json()
        self.assertEqual([(entry["path"], entry["count"]) for entry in directories], [(str(self.root.resolve()), 2)])

        group = self.client.post("/api/v1/projects/default/folders", json={"name": "Foley"}).json()["folder_id"]
        file_id = self.items()["files"][0]["id"]
        memberships = f"/api/v1/projects/default/catalog/items/{file_id}/groups"
        for action, expected in (("group", 1), ("ungroup", 0)):
            self.client.post("/api/v1/projects/default/catalog/update", json={
                "ids": [file_id], "action": action, "value": group
            }).raise_for_status()
            self.assertEqual(self.client.get(memberships).json(), [{"id": group, "name": "Foley", "member": expected}])
            self.assertEqual(self.items(group=group)["total"], expected)

    def test_filename_categories_keep_tags_and_follow_source_renames(self):
        names = ("BootFootstep02.wav", "现场脚步_01.wav", "floodwater.wav", "Door_Impact.wav")
        paths = [audio_file(self.root / name) for name in names]
        self.client.post("/api/v1/projects/default/imports",
                         json={"file_paths": list(map(str, paths))}).raise_for_status()

        def categories():
            response = self.client.get("/api/v1/projects/default/catalog/facets")
            response.raise_for_status()
            return {row["name"]: row["count"] for row in response.json()["filename_categories"]}

        self.assertEqual(categories(), {"footsteps": 2})
        self.assertEqual(self.items(filename_category="footsteps", folder=str(self.root))["total"], 2)
        asset, = self.items(q="Boot", filename_category="footsteps")["files"]
        self.client.post("/api/v1/projects/default/catalog/update", json={
            "ids": [asset["id"]], "action": "tags", "value": ["Foley"],
        }).raise_for_status()
        self.assertEqual(self.items(tag="Foley", filename_category="footsteps")["total"], 1)

        destination = self.root / "Car_Start.wav"
        paths[0].rename(destination)
        self.client.post("/api/v1/projects/default/catalog/relocate", json={
            "file_id": asset["id"], "destination": str(destination),
        }).raise_for_status()
        self.assertEqual(categories(), {"footsteps": 1, "vehicles": 1})
        moved, = self.items(tag="Foley", filename_category="vehicles")["files"]
        self.assertEqual(moved["id"], asset["id"])

    def test_filename_categories_index_existing_library_during_migration(self):
        path = self.root / "prior-version.db"
        with (
            patch("core.database.SCHEMA_VERSION", 5),
            patch.object(catalog, "migrate_filename_categories"),
            patch.object(catalog, "migrate_tag_folders"),
        ):
            previous = DatabaseManager(str(path))
            with previous.get_cursor() as cur:
                cur.execute("""INSERT INTO files(file_uuid,project_id,path,canonical_path,filename,tags)
                    VALUES ('previous','default','Rain.wav','Rain.wav','Rain.wav','["Storm"]')""")

        migrated = DatabaseManager(str(path))
        found, = catalog.list_items(migrated, "default", filename_category="weather", tag="Storm")["files"]
        self.assertEqual(found["id"], "previous")
        self.assertTrue(Path(f"{path}.pre-v5-to-v{SCHEMA_VERSION}.bak").is_file())

    def test_tag_folders_scope_membership_and_delete_without_changing_tags(self):
        source = audio_file(self.root / "Door_Open.wav")
        self.client.post("/api/v1/projects/default/imports",
                         json={"file_paths": [str(source)]}).raise_for_status()
        asset, = self.items()["files"]
        root = "/api/v1/projects/default/catalog"
        self.client.post(root + "/update", json={
            "ids": [asset["id"]], "action": "tags", "value": ["Foley"],
        }).raise_for_status()
        first = self.client.post(root + "/tag-folders", json={"name": " SFX "}).raise_for_status().json()
        second = self.client.post(root + "/tag-folders", json={"name": "Outdoor"}).raise_for_status().json()
        self.assertEqual(first["name"], "SFX")
        self.assertEqual(self.client.post(root + "/tag-folders", json={"name": "sfx"}).status_code, 409)
        other = self.client.post("/api/v1/projects", json={"name": "Other"}).json()["project_id"]
        other_root = f"/api/v1/projects/{other}/catalog"
        other_folder = self.client.post(other_root + "/tag-folders", json={"name": "SFX"}).raise_for_status().json()

        def assign(folder_id):
            return self.client.put(root + "/tag-folder-assignment", json={"tag": "Foley", "folder_id": folder_id})

        def folder_for_tag():
            tag, = self.client.get(root + "/facets").raise_for_status().json()["tags"]
            self.assertEqual((tag["name"], tag["count"]), ("Foley", 1))
            return tag["folder_id"]

        self.assertEqual(assign(other_folder["id"]).status_code, 404)
        self.assertEqual(self.client.delete(f"{other_root}/tag-folders/{first['id']}").status_code, 404)
        for folder_id in (first["id"], second["id"], None, first["id"]):
            assign(folder_id).raise_for_status()
            self.assertEqual(folder_for_tag(), folder_id)
        self.client.delete(f"{root}/tag-folders/{first['id']}").raise_for_status()
        self.assertIsNone(folder_for_tag())
        self.assertEqual(self.items(q="Foley", tag="Foley")["files"][0]["id"], asset["id"])
        self.assertTrue(source.is_file())

    def test_missing_file_and_relocation_preserve_identity(self):
        folder = self.root / "input"
        folder.mkdir()
        audio = audio_file(folder / "source.wav")
        self.import_folder(folder)
        asset = self.items()["files"][0]
        moved = self.root / "moved.wav"
        audio.rename(moved)
        self.import_folder(folder)
        self.assertTrue(self.items()["files"][0]["missing"])
        result = self.client.post("/api/v1/projects/default/catalog/relocate", json={
            "file_id": asset["id"], "destination": str(moved)
        })
        self.assertEqual(result.status_code, 200, result.text)
        result = self.items(q="moved")["files"][0]
        self.assertEqual(result["id"], asset["id"])
        self.assertFalse(result["missing"])

    def test_root_relocation_preserves_edits_and_detects_changed_audio(self):
        folder = self.root / "input"
        folder.mkdir()
        path = audio_file(folder / "source.wav")
        source_id = self.import_folder(folder)["source_id"]
        item = self.items()["files"][0]
        self.client.post("/api/v1/projects/default/catalog/update", json={
            "ids": [item["id"]], "action": "metadata",
            "value": {"title": "木质脚步", "description": "潮湿走廊"}
        }).raise_for_status()
        moved = self.root / "moved"
        folder.rename(moved)
        offline = self.client.post(f"/api/v1/projects/default/sources/{source_id}/scan")
        job = self.client.get(f"/api/v1/jobs/{offline.json()['job_id']}").json()
        self.assertEqual(job["stage"], "partial")
        self.assertFalse(self.items()["files"][0]["missing"])
        audio_file(moved / path.name, frequency=330)
        result = self.client.post("/api/v1/projects/default/catalog/relocate", json={
            "source_id": source_id, "destination": str(moved)
        })
        result.raise_for_status()
        job = self.client.get(f"/api/v1/jobs/{result.json()['job_id']}").json()
        self.assertEqual(job["imported"], 1)
        self.assertEqual(self.items(q="走廊")["files"][0]["id"], item["id"])
        self.assertEqual(self.items(q="脚步")["files"][0]["title"], "木质脚步")

    def test_probe_failure_is_searchable_and_retryable(self):
        file = self.root / "broken.wav"
        file.write_bytes(b"incomplete")
        job = self.import_folder(self.root)
        self.assertEqual((job["stage"], job["failures"]), ("partial", 1))
        first = self.items(q="broken")["files"][0]
        self.assertTrue(first["probe_error"])
        audio_file(file)
        retry = self.client.post(f"/api/v1/jobs/{job['id']}/retry")
        retry.raise_for_status()
        result = self.client.get(f"/api/v1/jobs/{retry.json()['job_id']}").json()
        self.assertEqual((result["stage"], result["failures"]), ("done", 0))
        repaired = self.items(q="broken")["files"][0]
        self.assertEqual(repaired["id"], first["id"])
        self.assertEqual(repaired["sample_rate"], 48000)

    def test_playable_wave_with_legacy_tag_imports_and_displays_details(self):
        source = audio_file(self.root / "legacy.wav")
        tag = b"\xa9 Studio\x00"
        info = b"INFOICOP" + struct.pack("<I", len(tag)) + tag + b"\0"
        contents = source.read_bytes()[8:] + b"LIST" + struct.pack("<I", len(info)) + info
        source.write_bytes(b"RIFF" + struct.pack("<I", len(contents)) + contents)
        job = self.import_folder(self.root)
        self.assertEqual((job["stage"], job["failures"]), ("done", 0), job)
        item = self.items(q="legacy")["files"][0]
        self.assertEqual((item["duration"], item["sample_rate"], item["channels"]), (1, 48000, 1))
        base = f"/api/v1/files/{item['id']}"
        params = {"project_id": "default"}
        waveform = self.client.get(f"{base}/waveform", params=params).raise_for_status().json()
        self.assertTrue(waveform["peaks"])
        details = self.client.get(f"{base}/details", params=params).raise_for_status().json()
        self.assertEqual(details["audio"]["codec"], "pcm_s16le")

    def test_parametric_eq_and_reverb_process_the_preview(self):
        import numpy as np

        audio_file(self.root / "eq-tone.wav", frequency=1000)
        with wave.open(str(self.root / "reverb-impulse.wav"), "wb") as handle:
            handle.setparams((1, 2, 48000, 0, "NONE", "not compressed"))
            handle.writeframes(struct.pack("<h", 12000) + bytes((48000 - 1) * 2))
        self.import_folder(self.root)

        def preview(query, effects):
            item = self.items(q=query)["files"][0]
            response = self.client.post("/api/v1/preview", json={
                "project_id": "default", "rate": 48000, "channels": 1,
                "tracks": [{"clips": [{"file_id": item["id"], "duration": 1, "effects": effects}]}],
            })
            response.raise_for_status()
            with wave.open(io.BytesIO(response.content)) as streamed:
                self.assertEqual(streamed.getnframes(), 48000)
                return np.frombuffer(streamed.readframes(48000), dtype="<i2").astype(float)

        dry = preview("eq-tone", [])
        cut = preview("eq-tone", [{"kind": "eq", "bands": [
            {"shape": "bell", "frequency": 1000, "gain": -12, "q": 2.5}
        ]}])
        self.assertAlmostEqual(20 * math.log10(cut[16000:].std() / dry[16000:].std()), -12, places=1)
        reverb = {"kind": "reverb", "values": {"mix": 100, "size": 60, "damping": 45, "width": 100}}
        room = preview("reverb-impulse", [reverb])
        self.assertEqual(room[0], 0)
        self.assertGreater(np.max(np.abs(room[12000:18000])), 20)
        reverb["values"]["mix"] = 25
        blended = preview("reverb-impulse", [reverb])
        self.assertAlmostEqual(blended[0], 9000, delta=2)

    def test_rendered_tail_matches_delivery_and_can_be_previewed_from_inside_tail(self):
        source = self.root / "dry-click.wav"
        with wave.open(str(source), "wb") as handle:
            handle.setparams((1, 2, 48000, 0, "NONE", "not compressed"))
            handle.writeframes(bytes(2 * 47999) + struct.pack("<h", 24000))
        self.import_folder(self.root)
        asset = self.items(q="dry-click")["files"][0]
        clip = {"file_id": asset["id"], "duration": 1}
        reverb = {"kind": "reverb", "values": {"mix": 75, "size": 80, "damping": 45, "width": 100}}
        session = {"project_id": "default", "rate": 48000, "channels": 1, "include_tail": True}
        media = self.root / "daw"
        media.mkdir()
        exported = self.client.post("/api/v1/delivery", headers=self.headers, json={
            "project_id": "default", "directory": str(media), "bits": 16,
            "clip": {**clip, "effects": [reverb]},
        }).raise_for_status().json()
        with wave.open(exported["path"], "rb") as wav:
            self.assertGreater(wav.getnframes(), 48000)
            actual = wav.readframes(wav.getnframes())
        for placement in ("clip", "track", "master"):
            with self.subTest(placement=placement):
                job = {**session, "tracks": [{"clips": [clip]}]}
                if placement == "clip":
                    job["tracks"][0]["clips"] = [{**clip, "effects": [reverb]}]
                elif placement == "track":
                    job["tracks"][0]["effects"] = [reverb]
                else:
                    job["master_effects"] = [reverb]
                response = self.client.post("/api/v1/preview", json=job).raise_for_status()
                self.assertEqual(response.headers["X-SoundBot-PCM"], "48000/1")
                self.assertEqual(response.content, actual)
                seek = self.client.post("/api/v1/preview", json={**job, "start": 1.02}).raise_for_status()
                expected = np.frombuffer(actual, dtype="<i2")[round(48000 * 1.02):]
                # Quiet blocks may be segmented differently after a seek.
                np.testing.assert_allclose(np.frombuffer(seek.content, dtype="<i2"), expected, atol=3)

    def test_source_metadata_and_embedded_artwork_for_production_wave(self):
        from PIL import Image

        source = tagged_wave(self.root / "recorded-room.wav")
        audio_file(self.root / "unmarked.wav")
        original = delivery.sha256(source)
        self.import_folder(self.root)
        items = {item["filename"]: item["id"] for item in self.items()["files"]}
        base = f"/api/v1/files/{items[source.name]}"
        params = {"project_id": "default"}
        details = self.client.get(f"{base}/details", params=params).raise_for_status().json()
        self.assertEqual(details["audio"]["bit_depth"], 16)
        self.assertEqual(details["audio"]["codec"], "pcm_s16le")
        self.assertEqual(details["tags"]["embedded"]["artist"], "Field Unit")
        self.assertEqual(details["tags"]["embedded"]["MICROPHONE"], "Stereo pair")
        self.assertEqual(details["ixml"]["TAKE"], "2")
        self.assertEqual(details["bwf"]["originator"], "Stage Crew")
        self.assertEqual(details["bwf"]["loudness_value"], "-23.00")
        self.assertEqual(details["markers"], [{"id": 7, "sample": 24000}])
        cover = self.client.get(f"{base}/artwork", params=params).raise_for_status()
        info = json.loads(cover.headers["X-SoundBot-Artwork"])
        self.assertEqual((info["role"], info["description"], info["format"]), (3, "Front artwork", "WEBP"))
        self.assertEqual((info["width"], info["height"]), (1250, 900))
        with Image.open(io.BytesIO(cover.content)) as preview:
            self.assertLessEqual(max(preview.size), 480)
        self.assertEqual(self.client.get(f"/api/v1/files/{items['unmarked.wav']}/artwork",
                                         params=params).status_code, 204)
        self.assertEqual(delivery.sha256(source), original)

    def test_lazy_waveform_preview_and_atomic_daw_delivery(self):
        media = self.root / "daw"
        media.mkdir()
        source = audio_file(self.root / "tone.wav")
        self.import_folder(self.root)
        asset = self.items(q="tone")["files"][0]
        identifier = asset["id"]
        batch = {"project_id": "default", "file_ids": [identifier], "cached_only": True}
        self.assertFalse(self.client.post("/api/v1/waveforms/batch", json=batch).json()["items"][0]["ok"])
        peaks = self.client.get(f"/api/v1/files/{identifier}/waveform", params={"project_id": "default"}).json()
        self.assertEqual(len(peaks["peaks"]), 2000)
        compact = self.client.post("/api/v1/waveforms/batch", json={**batch, "points": 256}).json()["items"][0]
        self.assertTrue(compact["cached"])
        self.assertEqual(len(compact["peaks"]), 256)
        self.assertEqual(compact["source_fingerprint"], peaks["source_fingerprint"])
        self.assertAlmostEqual(max(compact["peaks"]), max(peaks["peaks"]), places=4)
        self.assertTrue(self.client.post("/api/v1/waveforms/batch", json=batch).json()["items"][0]["cached"])
        clip = {"file_id": identifier, "offset": 0.25, "duration": 0.5, "fade_in": 0.025}
        preview = self.client.post("/api/v1/preview", json={
            "project_id": "default", "rate": 48000, "channels": 1, "tracks": [{"clips": [clip]}]
        })
        self.assertEqual(preview.status_code, 200, preview.text if preview.status_code != 200 else "")
        with wave.open(io.BytesIO(preview.content)) as streamed:
            self.assertEqual(streamed.getnframes(), 24000)
            frames = struct.unpack("<24000h", streamed.readframes(24000))
        self.assertLess(max(map(abs, frames[:150])), 1500)
        self.assertGreater(max(map(abs, frames[2000:2500])), 7000)
        request = {"project_id": "default", "clip": clip, "directory": str(media)}
        self.assertEqual(self.client.post("/api/v1/delivery", json=request).status_code, 403)
        original = delivery.sha256(source)
        first = self.client.post("/api/v1/delivery", headers=self.headers, json=request)
        self.assertEqual(first.status_code, 200, first.text)
        second = self.client.post("/api/v1/delivery", headers=self.headers, json=request)
        self.assertEqual(first.json(), second.json())
        path = Path(first.json()["path"])
        with wave.open(str(path)) as output:
            self.assertEqual((output.getsampwidth(), output.getnframes()), (3, 24000))
        self.assertEqual(list(media.resolve().iterdir()), [path])
        self.assertEqual(delivery.sha256(source), original)
        self.client.post("/api/v1/projects/default/imports", json={"file_paths": [str(path)]}).raise_for_status()
        third = self.client.post("/api/v1/delivery", headers=self.headers, json=request).raise_for_status().json()
        self.assertNotEqual(third["path"], str(path))
        self.assertEqual(delivery.sha256(third["path"]), delivery.sha256(path))
        outdated = self.client.post("/api/v1/delivery", headers=self.headers,
                                    json={**request, "source_fingerprint": "outdated"})
        self.assertEqual(outdated.status_code, 422)
        self.assertEqual(len(list(media.iterdir())), 2)

    def test_middleware_folder_workflow_renders_without_mutating_source_or_project(self):
        clip = audio_file(self.root / "Library effect.wav", 540)
        self.import_folder(self.root)
        asset = self.items(q="Library effect")["files"][0]
        for host, suffix, directory in [("fmod", ".fspro", "Assets"), ("cri", ".atmcproject", "Materials")]:
            with self.subTest(host=host):
                project = self.root / f"Demo {host}{suffix}"
                project.write_bytes(b"authoring project data")
                folder = self.root / directory
                nested = folder / "Room"
                nested.mkdir(parents=True)
                source = audio_file(nested / "Impact # 中文.wav")
                original = delivery.sha256(source)
                (folder / "output.hca").write_bytes(b"not a source")
                (folder / "output.bank").write_bytes(b"not a source")
                if os.name != "nt":
                    (nested / "alias.wav").symlink_to(clip)
                settings = {"host": host, "project_path": str(project), "source_directory": str(folder)}
                url = "/api/v1/middleware/connect"
                self.assertEqual(self.client.post(url, json=settings).status_code, 403)
                wrong_host = {**settings, "host": "cri" if host == "fmod" else "fmod"}
                self.assertEqual(self.client.post(url, headers=self.headers, json=wrong_host).status_code, 422)
                connected = self.client.post(url, headers=self.headers, json=settings).raise_for_status().json()
                self.assertEqual((connected["host"], connected["delivery"]), (host, "new_wave"))
                self.assertEqual([item["path"] for item in connected["sources"]], [f"Room/{source.name}"])
                identifier = connected["sources"][0]["id"]
                select = f"/api/v1/middleware/sources/{identifier}/select"
                selected = self.client.post(select, headers=self.headers).raise_for_status().json()
                token = selected["token"]
                peaks = self.client.get(f"/api/v1/middleware/selection/{token}/waveform").raise_for_status().json()
                self.assertEqual(len(peaks["peaks"]), 2000)
                session = {"token": token, "project_id": "default", "rate": 48000, "channels": 1,
                           "tracks": [{"clips": [{"middleware_token": token, "duration": 0.25, "gain": -3}]},
                                      {"clips": [{"file_id": asset["id"], "start": 0.1, "duration": 0.25}]}]}
                with wave.open(io.BytesIO(self.client.post("/api/v1/preview", json=session).raise_for_status().content)) as preview:
                    self.assertEqual((preview.getframerate(), preview.getnframes()), (48000, 16800))
                url = "/api/v1/middleware/deliver"
                self.assertEqual(self.client.post(url, json=session).status_code, 403)
                first = self.client.post(url, headers=self.headers, json=session).raise_for_status().json()
                self.assertEqual(first["status"], "file_delivered")
                self.assertEqual(first["registration"], "pending")
                second = self.client.post(url, headers=self.headers, json=session).raise_for_status().json()
                self.assertEqual(first, second)
                target = Path(first["path"])
                self.assertEqual(target.parent, folder.resolve())
                self.assertNotEqual(target, source)
                with wave.open(str(target)) as rendered:
                    self.assertEqual((rendered.getsampwidth(), rendered.getnframes()), (3, 16800))
                    self.assertTrue(any(rendered.readframes(16800)))
                self.assertEqual(project.read_bytes(), b"authoring project data")
                self.assertEqual(delivery.sha256(source), original)
                self.assertFalse(list(folder.glob("*.part")))
                audio_file(source, 350)
                self.assertEqual(self.client.post(url, headers=self.headers, json=session).status_code, 422)
                self.client.post("/api/v1/middleware/disconnect", headers=self.headers).raise_for_status()
                self.assertEqual(self.client.get(f"/api/v1/middleware/selection/{token}/waveform").status_code, 422)

    def test_wwise_revalidates_binding_and_can_restore(self):
        wproj = self.root / "Game.wproj"
        wproj.touch()
        originals = self.root / "Originals"
        originals.mkdir()
        original = audio_file(originals / "impact.wav")
        original_digest = delivery.sha256(original)
        source = {"id": "source", "name": "impact", "path": "\\Actor-Mixer\\Unit\\Folder\\Sound\\impact",
                  "parent": {"id": "sound"}, "originalWavFilePath": str(original)}

        class Authoring:
            async def project(self):
                return {"id": "project", "name": "Game", "path": str(wproj)}

            async def sources(self):
                return [source]

            async def sounds(self, *, colors=False):
                row = {"id": "sound", "path": "\\Actor-Mixer\\Unit\\Folder\\Sound", "@IsVoice": False}
                return [{**row, "@@Color": 3} if colors else row]

            async def explorer_objects(self, sources):
                return [
                    {"id": "unit", "path": "\\Actor-Mixer\\Unit", "type": "WorkUnit", "@Color": 2},
                    {"id": "folder", "path": "\\Actor-Mixer\\Unit\\Folder", "type": "Folder", "@@Color": 4},
                ]

        from contextlib import asynccontextmanager

        @asynccontextmanager
        async def local_authoring(_url):
            yield Authoring()

        with patch.object(wwise, "_connection", local_authoring):
            connected = self.client.post("/api/v1/middleware/connect", headers=self.headers, json={"host": "wwise"}).raise_for_status().json()
            self.assertEqual(connected["sources"][0]["color"], "#086868")
            self.assertEqual(connected["objects"]["\\Actor-Mixer\\Unit"],
                             {"id": "unit", "type": "WorkUnit", "color": "#1a55cb"})
            self.assertEqual(connected["objects"]["\\Actor-Mixer\\Unit\\Folder"]["type"], "Folder")
            selected = self.client.post("/api/v1/middleware/sources/source/select", headers=self.headers, json={})
            selected.raise_for_status()
            token = selected.json()["token"]
            result = self.client.post("/api/v1/middleware/deliver", headers=self.headers, json={
                "token": token, "project_id": "default", "tracks": [{
                    "clips": [{"middleware_token": token, "duration": 0.5, "gain": -3}]
                }]
            })
            self.assertEqual(result.status_code, 200, result.text)
            self.assertNotEqual(delivery.sha256(original), original_digest)
            self.assertEqual(result.json()["conversion"], "unverified")
            backup = result.json()["backup_id"]
            self.client.post(f"/api/v1/wwise/backups/{backup}/restore", headers=self.headers).raise_for_status()
            self.assertEqual(delivery.sha256(original), original_digest)
            self.assertFalse(list(originals.glob("*.part")))

    def test_interrupted_replacement_recovers_registered_original(self):
        original = audio_file(self.root / "source.wav")
        digest = delivery.sha256(original)
        with delivery.staging(self.root) as stage:
            audio_file(stage, frequency=330)
            delivery.backup_and_replace(stage, original, digest)
        self.assertNotEqual(delivery.sha256(original), digest)
        delivery.recover_managed_files()
        self.assertEqual(delivery.sha256(original), digest)
        self.assertFalse(list(self.root.glob("*.part")))

    def test_waapi_uses_wamp_call_options(self):
        class Socket:
            async def send(inner, payload):
                self.assertEqual(json.loads(payload), [
                    48, 1, {"return": ["id", "path"]}, "ak.wwise.core.object.get",
                    [], {"waql": "$ from type AudioFileSource"},
                ])

            async def recv(inner):
                return json.dumps([50, 1, {}, [], {"return": [{"id": "source", "path": "path"}]}])

        client = wwise._WAAPI(Socket())
        rows = asyncio.run(client.objects("$ from type AudioFileSource", ["id", "path"]))
        self.assertEqual(rows, [{"id": "source", "path": "path"}])


if __name__ == "__main__":
    unittest.main()
