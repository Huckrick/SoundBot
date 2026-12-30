#!/usr/bin/env python3
"""Exercise the Rust probe against a current Python-generated SoundBot snapshot."""

import argparse
import asyncio
import base64
import io
import json
import logging
import math
import os
from pathlib import Path
import sqlite3
import struct
import subprocess
import sys
import tempfile
import time
import uuid
import wave
from contextlib import closing
from dataclasses import replace
from unittest.mock import patch
from zipfile import ZIP_DEFLATED, ZipFile

import numpy as np

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "backend"))

from core import catalog
from core.audio_service import AudioService
from core.database import CREATE_TABLE_SQL, DatabaseManager, canonicalize_path
from core.editing import Clip, Track, mix, read_region, write_wave
from core import rust_worker
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client
from mcp.server.mcpserver import MCPServer
from mcp.types import AudioContent, CallToolResult


def generate_tone(path):
    frames = [(index % 1024 - 512, 512 - index % 1024) for index in range(24000)]
    with wave.open(str(path), "wb") as handle:
        handle.setparams((2, 2, 48000, 0, "NONE", "not compressed"))
        handle.writeframes(b"".join(struct.pack("<hh", *frame) for frame in frames))
    return frames


def create_fixture(root):
    assets = root / "测试 音源"
    assets.mkdir()
    source = assets / "Metal impact 中文.wav"
    reference = generate_tone(source)
    generate_tone(assets / "Metal knock door.wav")
    generate_tone(root / "outside.wav")
    outside = root / "outside.wav"
    with patch.dict(os.environ, {"SOUNDBOT_USER_DATA_DIR": str(root / "data")}):
        original = root / "original.sqlite"
        db = DatabaseManager(str(original))
        try:
            job = catalog.create_import(db, "default", paths=[str(source), str(assets / "Metal knock door.wav"), str(outside)])
            catalog.run_import(db, job)
            queries = {query: catalog.list_items(db, "default", query=query)
                       for query in ("metal", "中文", "outside", "")}
            assert {query: len(page["files"]) for query, page in queries.items()} == {
                "metal": 2, "中文": 1, "outside": 1, "": 3
            }
        finally:
            db.close()
        snapshot = root / "snapshot.sqlite"
        with closing(sqlite3.connect(original)) as src, closing(sqlite3.connect(snapshot)) as dst:
            src.backup(dst)
    return assets, source, reference, snapshot, queries


def check(executable, root, run_desktop, cargo):
    assets, source, reference, snapshot, queries = create_fixture(root)
    environment = {**os.environ,
                   "SOUNDBOT_RUST_SNAPSHOT": str(snapshot),
                   "SOUNDBOT_RUST_AUDIO_ROOT": str(assets)}
    if os.name == "nt":
        sqlite = executable.with_name("sqlite3.dll")
        if sqlite.is_file():
            environment["SOUNDBOT_SQLITE_DLL"] = str(sqlite)
        else:
            assert environment.get("SOUNDBOT_SQLITE_DLL"), "Configure the pinned SQLite DLL for Windows migration tests"

    before_db = snapshot.read_bytes()
    before_audio = source.read_bytes()
    asset = queries["中文"]["files"][0]["id"]
    outside_id = queries["outside"]["files"][0]["id"]
    for query, expected in queries.items():
        result = subprocess.run([executable, "--check-search", "default", query], env=environment,
                                capture_output=True, text=True, encoding="utf-8", check=True)
        actual = json.loads(result.stdout)
        assert [row["id"] for row in actual["files"]] == [row["id"] for row in expected["files"]], (query, actual)
    audio = asyncio.run(read_stdio_audio(executable, environment, asset))
    assert audio.mime_type == "audio/wav"
    with wave.open(io.BytesIO(base64.b64decode(audio.data, validate=True))) as wav:
        assert (wav.getnchannels(), wav.getsampwidth(), wav.getframerate(), wav.getnframes()) == (2, 2, 48000, 12000)
        assert list(struct.iter_unpack("<hh", wav.readframes(wav.getnframes()))) == reference[6000:18000]
    for args in [("default", outside_id, "0", "0.25"), ("other", asset, "0", "0.25"),
                 ("default", asset, "NaN", "0.25"), ("default", asset, "0", "31")]:
        result = subprocess.run([executable, "--check-preview", *args], env=environment,
                                capture_output=True, text=True)
        assert result.returncode != 0 and not result.stdout, result.stdout
    if run_desktop:
        run_desktop(executable, environment, asset)
        loopback_integrated(executable, root)
    if cargo:
        subprocess.run([cargo, "test", "--locked", "--offline", "--manifest-path",
                        str(ROOT / "rust-backend/Cargo.toml"), "shared_snapshot_http_contract",
                        "--", "--ignored"], env=environment, check=True)
    assert snapshot.read_bytes() == before_db
    assert source.read_bytes() == before_audio
    print("Rust and Python search agree on 4 queries; WAV AudioContent, frame selection and read-only scope passed.")
    check_shared_worker(executable, root / "original.sqlite", assets, source)
    check_import_worker(executable, root)
    check_wave_variants(executable, root)
    check_mix_worker(executable, root, source)
    check_native_database(executable, root, snapshot, environment, asset, run_desktop)
    check_automation_workflow(executable, root, source, snapshot, asset)
    asyncio.run(check_native_stdio(executable, root))
    if cargo:
        check_native_ucs(root, cargo, environment)
    if os.environ.get("SOUNDBOT_NATIVE_FFMPEG_LIBS") or (executable.parent / "ffmpeg").is_dir():
        check_native_media(executable, root, cargo, environment)


async def check_native_stdio(executable, root):
    expected = json.loads((ROOT / "config/automation_contract.json").read_text(encoding="utf-8"))["tools"]
    params = StdioServerParameters(command=str(executable), args=["--mcp-stdio", "--client-id", "0" * 32],
                                   env={**os.environ, "SOUNDBOT_USER_DATA_DIR": str(root / "unauthorized-profile")})
    for operation in ("initialize", "discover"):
        async with stdio_client(params) as (read, write):
            async with ClientSession(read, write) as session:
                await getattr(session, operation)()
                result = await session.list_tools()
                assert [tool.model_dump(by_alias=True, exclude_none=True) for tool in result.tools] == expected
                reply = await session.call_tool("get_context", {})
                assert reply.is_error and json.loads(reply.content[0].text)["code"] == "soundbot_unavailable"
    print(f"Native stdio negotiated both protocol generations and returned all {len(expected)} tools.")


async def check_native_live_stdio(executable, environment, client_id, expected_asset):
    params = StdioServerParameters(command=str(executable), args=["--mcp-stdio", "--client-id", client_id],
                                   env=environment)
    async with asyncio.timeout(30), stdio_client(params) as (read, write):
        async with ClientSession(read, write) as session:
            await session.discover()

            async def call(name, **arguments):
                reply = await session.call_tool(name, arguments)
                assert not reply.is_error, reply
                return reply

            async def result(name, **arguments):
                return json.loads((await call(name, **arguments)).content[0].text)

            async def completed(job):
                while job["state"] in {"pending", "running"}:
                    await asyncio.sleep(.025)
                    job = await result("get_job", job_id=job["job_id"])
                assert job["state"] == "completed", job
                return job

            context = await result("get_context")
            assert context["capabilities"]["render_audition"]
            found = await result("search_sounds", request={"library_id": "default", "query": "中文"})
            assert found["files"][0]["id"] == expected_asset, found
            workflow = found["workflow_id"]
            reply = await call("get_audio_previews", request={
                "workflow_id": workflow,
                "clips": [{"asset_id": expected_asset, "start": .125, "duration": .25}],
            })
            [preview] = [item for item in reply.content if item.type == "audio"]
            pcm = base64.b64decode(preview.data, validate=True)
            assert preview.mime_type == "audio/wav"
            with wave.open(io.BytesIO(pcm)) as wav:
                assert (wav.getnchannels(), wav.getframerate(), wav.getnframes()) == (2, 48000, 12000)
            assert json.loads(reply.content[0].text)["usage"]["sent_seconds"] == .25
            queued = await completed(await result("get_audio_previews", request={
                "library_id": "default", "include_audio": False,
                "clips": [{"asset_id": expected_asset, "duration": .1},
                          {"asset_id": expected_asset, "start": .125, "duration": .25}],
            }))
            assert queued["usage"]["sent_seconds"] == 0
            single = await call("get_job", job_id=queued["job_id"], include_audio=True, preview_index=1)
            assert [item.data for item in single.content if item.type == "audio"] == [preview.data]
            assert json.loads(single.content[0].text)["usage"]["sent_seconds"] == .25
            limited = await result("search_sounds", request={"query": "中文", "audio_budget_seconds": 1})
            batch = await session.call_tool("get_audio_previews", {"request": {
                "workflow_id": limited["workflow_id"],
                "clips": [{"asset_id": expected_asset, "duration": .5}] * 3,
            }})
            assert batch.is_error and all(item.type != "audio" for item in batch.content)
            error = json.loads(batch.content[0].text)
            assert error["code"] == "audio_budget_exceeded"
            status = await result("get_job", job_id=error["job_id"])
            assert status["usage"]["sent_seconds"] == 0

            rendered = await completed(await result("render_mix", request={
                "workflow_id": workflow, "idempotency_key": "native-render", "bits": 16,
                "tracks": [{"clips": [{"file_id": expected_asset, "offset": .125, "duration": .25}]}],
            }))
            audition = await call("get_job", job_id=rendered["job_id"], include_audio=True,
                                  audio_start=.05, audio_duration=.1)
            assert json.loads(audition.content[0].text)["result"] == rendered["result"]
            [mix] = [item for item in audition.content if item.type == "audio"]
            with wave.open(io.BytesIO(base64.b64decode(mix.data, validate=True))) as wav:
                assert wav.getnframes() == 4800
                assert wav.readframes(4800) == pcm[44 + 2400 * 4:44 + 7200 * 4]
            exported = await completed(await result("export_audio", request={
                "result_id": rendered["result"]["result_id"],
                "directory_id": context["output_directories"][0]["id"], "idempotency_key": "native-export",
            }))
            assert Path(exported["result"]["path"]).read_bytes() == pcm
            invalid = await session.call_tool("get_job", {"job_id": exported["job_id"], "include_audio": True})
            assert invalid.is_error and json.loads(invalid.content[0].text)["code"] == "audio_unavailable"
    print("Native stdio and Rust desktop service shared catalog, PCM, render and export over loopback.")


def check_native_media(executable, root, cargo, environment=None):
    from check_frozen_audio_matrix import prepare_fixtures
    from core.effects import Effect, analyze, process

    media_env = dict(environment or os.environ)
    assert subprocess.check_output([executable, "--native-ffmpeg-check"], env=media_env).strip() == b"ffmpeg/8"
    format_fixtures = root / "native-formats"
    for path in prepare_fixtures(format_fixtures):
        native = json.loads(subprocess.check_output([executable, "--native-media-probe", path], env=media_env))
        expected = AudioService().probe(path)
        assert native["sample_rate"] == expected.sample_rate and native["channels"] == expected.channels, native
        if path.suffix.lower() != ".aac":
            assert abs(native["duration"] - expected.duration) < 0.15, native
    if cargo:
        sys.path.insert(0, str(ROOT / "tests"))
        from test_catalog_delivery import tagged_wave

        tagged_wave(format_fixtures / "native-artwork.wav")
        libraries = media_env.get("SOUNDBOT_NATIVE_FFMPEG_LIBS", str(executable.parent / "ffmpeg"))
        subprocess.run([cargo, "test", "--locked", "--offline", "--manifest-path",
                        str(ROOT / "rust-backend/Cargo.toml"), "native_compressed_desktop_media_contract",
                        "--", "--ignored"], env={**media_env, "SOUNDBOT_NATIVE_MEDIA_FIXTURES": str(format_fixtures),
                                                 "SOUNDBOT_NATIVE_FFMPEG_LIBS": libraries},
                       check=True)

    rate = 48_000
    for name, samples in {
        "stepped": np.sin(np.arange(rate * 8) * 2 * np.pi * 997 / rate) * np.repeat(
            [400, 2000, 9600, 4000], rate * 2
        ),
        "high": np.sin((np.arange(rate) + 0.25) * 2 * np.pi * 11_700 / rate) * 19_000,
        "short": np.sin(np.arange(1200) * 2 * np.pi * 2500 / rate) * 2000,
        "silence": np.zeros(4800),
    }.items():
        source = root / f"Native {name} WAV # 测试.wav"
        pcm = np.rint(samples).astype("<i2")
        with wave.open(str(source), "wb") as wav:
            wav.setparams((1, 2, rate, 0, "NONE", "not compressed"))
            wav.writeframes(pcm.tobytes())
        levels = json.loads(subprocess.check_output([executable, "--native-media-loudness", source], env=media_env))
        reference = analyze([pcm[:, None].astype(np.float32) / 32768], rate, 1)
        assert levels == reference, (name, levels, reference)

    dry_source = root / "Native stepped WAV # 测试.wav"
    frames = 20_011
    clip = {"path": str(dry_source), "start": 0, "frames": frames, "source_start": 0, "gain": 1,
            "pan": [], "fade_in_curve": "linear", "fade_out_curve": "linear"}
    track = {"clips": [clip], "gain": 1, "channels": 1, "auto_crossfade": False,
             "crossfade_curve": "linear", "crossfade_overrides": []}
    request = {"rate": rate, "channels": 1, "start": 0, "frames": frames, "tracks": [track],
               "native_media": True}
    effects = [{"kind": "eq", "values": {"low": -6, "high": 6}},
               {"kind": "compressor", "values": {"threshold": -18, "ratio": 4}},
               {"kind": "normalize", "values": {"target": -18, "peak": -1}}]

    def dry():
        return read_region(dry_source, 0, frames, rate, 1)

    reference = np.clip(np.concatenate(list(process(
        dry(), rate, 1, [Effect(e["kind"], e["values"]) for e in effects], measure=dry
    )))[:, 0], -1, 1)
    for level, key in ((clip, "effects"), (track, "effects"), (request, "master_effects")):
        level[key] = effects
        result = subprocess.check_output([executable, "--worker-mix"], input=json.dumps(request).encode(), env=media_env)
        assert result[:1] == b""
        np.testing.assert_allclose(np.frombuffer(result[1:], "<f4"), reference, atol=2e-6, rtol=0)
        del level[key]

    reverb = {"kind": "reverb", "values": {"mix": 60, "size": 60, "damping": 42, "width": 63}}
    reverb_effect = Effect(reverb["kind"], reverb["values"])
    clip["effects"] = [reverb]
    with patch.dict(os.environ, {"SOUNDBOT_RUST_WORKER": ""}):
        reference_tail = np.concatenate(list(mix(
            (Track((Clip(dry_source, 0, frames / rate, effects=(reverb_effect,)),)),),
            rate, 1, frames / rate, tails=True,
        )))[:, 0]
    request["tail_from"] = frames
    request["frames"] = frames + 8 * rate
    result = subprocess.check_output([executable, "--worker-mix"], input=json.dumps(request).encode())
    assert len(reference_tail) > frames
    np.testing.assert_allclose(np.frombuffer(result[1:], "<f4"), reference_tail, atol=2e-6, rtol=0)
    del clip["effects"], request["tail_from"]

    request["rate"] = 44_100
    expected_frames = round(frames * request["rate"] / rate)
    request["frames"] = clip["frames"] = expected_frames
    result = subprocess.check_output([executable, "--worker-mix"], input=json.dumps(request).encode())
    reference = np.concatenate(list(read_region(dry_source, 0, expected_frames, 44_100, 1)))[:, 0]
    np.testing.assert_allclose(np.frombuffer(result[1:], "<f4"), reference, atol=2e-6, rtol=0)
    print("Native format matrix, loudness, clip/track/master effects, reverb tail and resampling match the reference.")


def check_native_ucs(root, cargo, environment=None):
    path = root / "reference-keywords.xlsx"
    with ZipFile(path, "w", compression=ZIP_DEFLATED) as archive:
        archive.writestr("xl/workbook.xml", '<workbook xmlns:r="urn:relationships"><sheets><sheet r:id="rId1"/></sheets></workbook>')
        archive.writestr("xl/_rels/workbook.xml.rels",
                         '<Relationships><Relationship Id="rId1" Target="/xl/worksheets/sheet1.xml"/></Relationships>')
        archive.writestr("xl/sharedStrings.xml",
                         "<sst><si><r><t>提</t></r><r><t>示音</t></r></si><si><t>alert, beep &amp; chime</t></si></sst>")
        archive.writestr("xl/worksheets/sheet1.xml", """<worksheet><sheetData>
            <row r="3">
              <c r="A3" t="inlineStr"><is><t>CatID</t></is></c>
              <c r="B3" t="inlineStr"><is><t>Category_zh</t></is></c>
              <c r="C3" t="inlineStr"><is><t>Synonyms - Comma Separated</t></is></c>
            </row>
            <row r="4">
              <c r="A4" t="inlineStr"><is><t>DEMO</t></is></c>
              <c r="B4" t="s"><v>0</v></c>
              <c r="C4" t="s"><v>1</v></c>
            </row>
        </sheetData></worksheet>""")
    subprocess.run([cargo, "test", "--locked", "--offline", "--manifest-path", str(ROOT / "rust-backend/Cargo.toml"),
                    "native_ucs_import_and_search", "--", "--ignored"],
                   env={**(environment or os.environ), "SOUNDBOT_NATIVE_UCS_FIXTURE": str(path)}, check=True)


def check_native_database(executable, root, snapshot, environment, asset, verify_loopback):
    def schema(path):
        with closing(sqlite3.connect(path)) as connection:
            return {
                (kind, name): tuple(row[1:6] for row in connection.execute(
                    "SELECT * FROM pragma_table_info(?)", (name,)
                )) if kind == "table" else sql
                for kind, name, sql in connection.execute(
                    "SELECT type,name,sql FROM sqlite_schema WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%'"
                )
            }

    fresh = root / "native-fresh"

    def initialize(profile):
        return subprocess.check_output(
            [executable, "--native-initialize"],
            env={**environment, "SOUNDBOT_USER_DATA_DIR": str(profile)},
        ).strip()

    assert initialize(fresh) == b"soundbot-native/1"
    fresh_schema = schema(fresh / "db" / "soundbot.db")
    expected_schema = schema(snapshot)
    assert fresh_schema == expected_schema, {
        key: (fresh_schema.get(key), expected_schema.get(key))
        for key in set(fresh_schema) | set(expected_schema)
        if fresh_schema.get(key) != expected_schema.get(key)
    }

    sound = root / "迁移 tone.wav"
    generate_tone(sound)
    for version in (0, 1, 2):
        early_profile = root / f"legacy-v{version}"
        early = early_profile / "db" / "soundbot.db"
        early.parent.mkdir(parents=True)
        canonical = canonicalize_path(str(sound))
        expected_uuid = str(uuid.uuid5(uuid.NAMESPACE_URL, f"soundbot:default:{canonical}"))
        expected_tags = ["保留"]
        with closing(sqlite3.connect(early)) as connection:
            if version < 2:
                connection.execute("CREATE TABLE files(path TEXT PRIMARY KEY, filename TEXT, tags TEXT)")
                if version == 1:
                    connection.executescript("""CREATE TABLE schema_meta
                        (key TEXT PRIMARY KEY,value TEXT NOT NULL,updated_at TEXT DEFAULT CURRENT_TIMESTAMP);
                        INSERT INTO schema_meta(key,value) VALUES ('schema_version','1');""")
                connection.execute("INSERT INTO files VALUES (?,?,?)",
                                   (str(sound), sound.name, json.dumps(expected_tags)))
            else:
                connection.executescript(CREATE_TABLE_SQL)
                connection.execute("INSERT INTO schema_meta(key,value) VALUES ('schema_version','2')")
                # Two stored path keys point to the same physical WAV on both hosts.
                for file_id, key, tags, duration in [
                    ("preferred-uuid", canonical, ["保留"], .5),
                    ("alias-uuid", canonical + "#old-key", ["别名"], 0),
                ]:
                    connection.execute("""INSERT INTO files(file_uuid,path,canonical_path,filename,duration,tags)
                        VALUES (?,?,?,?,?,?)""", (file_id, str(sound), key, sound.name, duration, json.dumps(tags)))
                    connection.execute("""INSERT INTO file_artifacts(project_id,file_uuid,kind,state)
                        VALUES ('default',?,'audio_vector','ready')""", (file_id,))
                connection.execute("""INSERT INTO index_manifests(project_id,kind,revision,state)
                    VALUES ('default','audio_vector',4,'ready')""")
                expected_uuid = "preferred-uuid"
                expected_tags.append("别名")
            connection.commit()
        assert initialize(early_profile) == b"soundbot-native/1"
        snapshot_name = early.with_name(f"soundbot.db.pre-v{version}-to-v9.bak")
        with closing(sqlite3.connect(early)) as connection, closing(sqlite3.connect(snapshot_name)) as original:
            [(file_uuid, key, tags)] = connection.execute("SELECT file_uuid,canonical_path,tags FROM files")
            assert (file_uuid, key, json.loads(tags)) == (expected_uuid, canonical, expected_tags)
            assert connection.execute("PRAGMA foreign_key_check").fetchall() == []
            assert original.execute("SELECT count(*) FROM files").fetchone()[0] == (2 if version == 2 else 1)
            if version == 2:
                assert connection.execute("SELECT state,revision FROM index_manifests").fetchone() == ("stale", 5)
                assert connection.execute("SELECT state FROM file_artifacts WHERE kind='audio_vector'").fetchone() == ("ready",)

    upgraded = root / "native-upgrade"
    database = upgraded / "db" / "soundbot.db"
    database.parent.mkdir(parents=True)
    with closing(sqlite3.connect(snapshot)) as source, closing(sqlite3.connect(database)) as target:
        source.backup(target)
        tables = target.execute("SELECT name FROM sqlite_schema WHERE type='table' AND name LIKE 'automation_%'").fetchall()
        for name, in tables:
            target.execute(f'DROP TABLE "{name}"')
        target.execute("UPDATE schema_meta SET value='8' WHERE key='schema_version'")
        target.commit()
    assert initialize(upgraded) == b"soundbot-native/1"
    backup = database.with_name("soundbot.db.pre-v8-to-v9.bak")
    with closing(sqlite3.connect(backup)) as connection:
        assert connection.execute("SELECT value FROM schema_meta WHERE key='schema_version'").fetchone()[0] == "8"
    with closing(sqlite3.connect(database)) as connection:
        assert connection.execute("SELECT value FROM schema_meta WHERE key='schema_version'").fetchone()[0] == "9"
        assert connection.execute("SELECT file_uuid FROM files WHERE file_uuid=?", (asset,)).fetchone()[0] == asset
        assert connection.execute("SELECT value FROM automation_settings WHERE key='enabled'").fetchone()[0] == "false"
    if verify_loopback:
        loopback(executable, {**environment, "SOUNDBOT_USER_DATA_DIR": str(upgraded)}, asset, native=True)
    for version in range(2, 8):
        legacy_profile = root / f"native-upgrade-v{version}"
        legacy = legacy_profile / "db" / "soundbot.db"
        legacy.parent.mkdir(parents=True)
        with closing(sqlite3.connect(upgraded / "db" / "soundbot.db")) as source, closing(sqlite3.connect(legacy)) as target:
            source.backup(target)
            catalog.configure_connection(target)
            target.execute("PRAGMA foreign_keys=OFF")
            for (table,) in target.execute("SELECT name FROM sqlite_schema WHERE type='table' AND name LIKE 'automation_%'").fetchall():
                target.execute(f'DROP TABLE "{table}"')
            target.execute("DROP TABLE library_excluded_folders")
            if version < 7:
                target.execute("DROP TABLE library_tag_folder_tags")
                target.execute("DROP TABLE library_tag_folders")
            if version < 6:
                target.execute("DROP INDEX idx_files_library_filename_category")
            if version < 5:
                target.execute("ALTER TABLE files DROP COLUMN imported_individually")
            if version < 4:
                for name in ("insert", "update", "delete"):
                    target.execute(f"DROP TRIGGER library_search_{name}")
                for name in ("name", "duration", "parent", "ucs", "favorite"):
                    target.execute(f"DROP INDEX idx_files_library_{name}")
                for name in ("library_search", "import_failures", "import_directories", "catalog_imports",
                             "library_group_files", "library_exclusions", "source_files", "library_sources"):
                    target.execute(f"DROP TABLE {name}")
                for column in ("title", "description", "user_title", "user_description", "keywords", "library_name",
                               "ucs", "format", "mtime_ns", "favorite", "missing", "probe_error"):
                    target.execute(f"ALTER TABLE files DROP COLUMN {column}")
            target.execute("UPDATE schema_meta SET value=? WHERE key='schema_version'", (str(version),))
            target.commit()
        assert initialize(legacy_profile) == b"soundbot-native/1"
        verification = legacy.with_name(f"soundbot.db.pre-v{version}-to-v9.bak")
        with closing(sqlite3.connect(verification)) as backup_db, closing(sqlite3.connect(legacy)) as migrated:
            assert backup_db.execute("SELECT value FROM schema_meta WHERE key='schema_version'").fetchone()[0] == str(version)
            assert migrated.execute("SELECT value FROM schema_meta WHERE key='schema_version'").fetchone()[0] == "9"
            assert migrated.execute("SELECT file_uuid FROM files WHERE file_uuid=?", (asset,)).fetchone()[0] == asset
            assert migrated.execute("SELECT count(*) FROM library_search").fetchone()[0] >= 1
    print("Rust initializes the compatible schema and upgrades v3–v8 catalogs with preserved UUIDs and rollback backups.")


def check_shared_worker(executable, database, assets, source):
    def pages(db):
        yield catalog.list_items(db, "default", query="中文", count=True)
        yield catalog.list_items(db, "default", folder=str(assets), sample_rate=48000, channels=2,
                                 audio_format="wav", min_duration=.2, max_duration=1, sort="folder", count=True)
        for sorting in ("newest", "name", "name_desc", "duration", "duration_desc", "folder"):
            first = catalog.list_items(db, "default", sort=sorting, limit=1, offset=1, count=True)
            yield first
            yield catalog.list_items(db, "default", sort=sorting, limit=1, cursor=first["next_cursor"])
        first = catalog.list_items(db, "default", query="Ｍｅｔａｌ", limit=1, count=True)
        yield first
        yield catalog.list_items(db, "default", query="Ｍｅｔａｌ", limit=1, cursor=first["next_cursor"])
        yield catalog.list_items(db, "default", query="!!!")

    def pcm(path, rate=48000, channels=2):
        return np.concatenate(list(read_region(path, .03125, 27000, rate, channels)))

    db = DatabaseManager(str(database))
    try:
        asset = catalog.list_items(db, "default", query="中文")["files"][0]["id"]
        nested = assets / "巢状 声音"
        nested.mkdir()
        generate_tone(nested / "Registered example.wav")
        job = catalog.create_import(db, "default", root=str(assets), recursive=True)
        catalog.run_import(db, job)
        db.create_user_folder("group-fixture", "default", "测试分组")
        catalog.mutate_items(db, "default", [asset], "group", "group-fixture")
        catalog.mutate_items(db, "default", [asset], "metadata",
                             {"title": "New title", "description": "New description", "tags": ["new"]})
        catalog.mutate_items(db, "default", [asset], "favorite", True)
        with patch.dict(os.environ, {"SOUNDBOT_RUST_WORKER": ""}):
            expected = list(pages(db))
            expected_filtered = catalog.list_items(db, "default", favorite=True, tag="new", file_id=asset)
            sources = catalog.sources(db, "default")
            assert sources and all(row["canonical_path"] == catalog.canonicalize_path(row["path"]) for row in sources)
            folders = catalog.folders(db, "default")
            children = catalog.folders(db, "default", str(assets))
            groups = catalog.asset_groups(db, "default", asset)
            baseline = pcm(source)
            resampled = pcm(source, rate=44100)
        with patch.dict(os.environ, {"SOUNDBOT_RUST_WORKER": str(executable)}):
            assert rust_worker.verify() == rust_worker.PROTOCOL
            with patch.object(db, "get_cursor", side_effect=AssertionError("Rust catalog fell back")):
                for index, (migrated, original) in enumerate(zip(pages(db), expected, strict=True)):
                    # The system and Python SQLite builds can differ by one ULP for BM25.
                    for actual_row, expected_row in zip(migrated["files"], original["files"], strict=True):
                        score = expected_row["rank"]
                        if score is not None:
                            assert abs(actual_row["rank"] - score) <= math.ulp(score)
                            actual_row["rank"] = score
                    cursor = original["next_cursor"]
                    if cursor and isinstance(cursor[0], float):
                        assert abs(migrated["next_cursor"][0] - cursor[0]) <= math.ulp(cursor[0])
                        migrated["next_cursor"][0] = cursor[0]
                    assert migrated == original, (index, migrated, original)
                assert catalog.list_items(db, "default", favorite=True, tag="new", file_id=asset) == expected_filtered
                assert catalog.sources(db, "default") == sources
                assert catalog.folders(db, "default") == folders
                assert catalog.folders(db, "default", str(assets)) == children
                assert catalog.asset_groups(db, "default", asset) == groups
            with patch("core.audio_service._av.open", side_effect=AssertionError("Rust PCM fell back")):
                np.testing.assert_array_equal(pcm(source), baseline)
                # Interrupt after the first block and verify capacity is released.
                for _ in range(10):
                    region = read_region(source, 0, 24000, 48000, 2)
                    assert next(region).shape == (8192, 2)
                    region.close()
                truncated = source.parent.parent / "truncated.wav"
                truncated.write_bytes(source.read_bytes()[:44 + 8192 * 4 + 128])
                region = read_region(truncated, 0, 24000, 48000, 2)
                assert next(region).shape == (8192, 2)
                try:
                    next(region)
                except ValueError as error:
                    assert "ended before the requested region" in str(error)
                else:
                    raise AssertionError("An interrupted PCM stream returned a partial block")
            np.testing.assert_array_equal(pcm(source, rate=44100), resampled)
            assert catalog.mutate_items(db, "default", [asset], "remove", None) == 1
            with patch.object(db, "get_cursor", side_effect=AssertionError("Rust catalog fell back")):
                assert catalog.list_items(db, "default", file_id=asset)["files"] == []
        check_waveform_worker(executable, source.parent.parent)
    finally:
        db.close()
    print("Live catalog parity, committed updates, exact PCM, cancellation and resampling compatibility passed.")


def check_waveform_worker(executable, root):
    service = AudioService(playback_cache_dir=root / "playback", waveform_work_dir=root / "waveform")
    for width, frames in ((1, 160), (2, 999), (3, 4851), (4, 24000)):
        path = root / f"mono-{width}.wav"
        pcm = bytearray()
        full_scale = 1 << (width * 8 - 1)
        for index in range(frames):
            value = (index * 1032397) % (2 * full_scale) - full_scale
            pcm.extend(bytes([value + 128]) if width == 1 else value.to_bytes(width, "little", signed=True))
        with wave.open(str(path), "wb") as handle:
            handle.setparams((1, width, 48000, 0, "NONE", "not compressed"))
            handle.writeframes(pcm)
        with patch.dict(os.environ, {"SOUNDBOT_RUST_WORKER": ""}):
            expected = service.waveform(path)
            expected_probe = service.probe(path)
            expected_region = np.concatenate(list(read_region(path, 0, frames, 48000, 1)))
            expected_stereo = np.concatenate(list(read_region(path, 0, frames, 48000, 2)))
        with patch.dict(os.environ, {"SOUNDBOT_RUST_WORKER": str(executable)}), patch(
            "core.audio_service._av.open", side_effect=AssertionError("Rust mono WAV fell back")
        ):
            actual = service.waveform(path)
            assert actual == expected, (width, frames)
            assert service.probe(path) == expected_probe
            actual_region = np.concatenate(list(read_region(path, 0, frames, 48000, 1)))
            np.testing.assert_array_equal(actual_region, expected_region)
            actual_stereo = np.concatenate(list(read_region(path, 0, frames, 48000, 2)))
            np.testing.assert_allclose(actual_stereo, expected_stereo, atol=1e-7, rtol=0)
    tagged = root / "tagged-pcm.wav"
    name = b"SoundBot test\0"
    info = b"INFOINAM" + struct.pack("<I", len(name)) + name + b"\0" * (len(name) % 2)
    data = path.read_bytes()[8:] + b"LIST" + struct.pack("<I", len(info)) + info
    tagged.write_bytes(b"RIFF" + struct.pack("<I", len(data)) + data)
    with patch.dict(os.environ, {"SOUNDBOT_RUST_WORKER": str(executable)}), patch(
        "core.audio_service._av.open", side_effect=AssertionError("RIFF INFO probe fell back")
    ):
        assert service.probe(tagged).tags["title"] == "SoundBot test"
    print("Rust mono waveforms, PCM probes and RIFF INFO match the existing decoder.")


def check_import_worker(executable, root):
    folder = root / "一批 音效"
    subfolder = folder / "Nested"
    subfolder.mkdir(parents=True)
    tone = io.BytesIO()
    with wave.open(tone, "wb") as wav:
        wav.setparams((1, 2, 48000, 0, "NONE", "not compressed"))
        wav.writeframes(b"\x01\x00" * 480)
    for index in range(260):
        (folder / f"clip-{index:03d}.WAV").write_bytes(tone.getvalue())
    (subfolder / "child.wav").write_bytes(tone.getvalue())
    (folder / "._resource.wav").write_bytes(tone.getvalue())
    (folder / "readme.txt").write_text("not audio", encoding="utf-8")
    broken = folder / "broken.wav"
    broken.write_bytes(b"corrupt WAV")
    db = DatabaseManager(str(root / "import-worker.sqlite"))
    try:
        with patch.dict(os.environ, {"SOUNDBOT_RUST_WORKER": str(executable)}):
            job = catalog.create_import(db, "default", root=str(folder))
            commit = catalog._commit_batch
            probed = rust_worker.probe_batch
            native_batches = []

            def cancel_after_first_batch(*args, **kwargs):
                commit(*args, **kwargs)
                db.update_job(job, cancel_requested=1)

            def track_probe(paths):
                results = probed(paths)
                assert results is not None, "The Rust batch did not answer"
                native_batches.append(len(paths))
                return results

            with patch.object(catalog, "_commit_batch", side_effect=cancel_after_first_batch), patch(
                "core.catalog.os.scandir", side_effect=AssertionError("The directory was scanned in Python")
            ), patch.object(rust_worker, "probe_batch", side_effect=track_probe), patch.object(
                rust_worker, "probe", side_effect=AssertionError("A WAV was probed using a separate worker")
            ):
                catalog.run_import(db, job)
            stopped = catalog.import_status(db, job)
            assert stopped["state"] == "cancelled" and stopped["discovered"] == 256, stopped
            with db.get_cursor() as cursor:
                original = {row["path"]: row["file_uuid"] for row in cursor.execute(
                    "SELECT path,file_uuid FROM files WHERE project_id='default'"
                )}
                cursor.execute("UPDATE jobs SET state='pending',cancel_requested=0 WHERE id=?", (job,))
            with patch("core.catalog.os.scandir", side_effect=AssertionError("The directory was scanned in Python")), patch(
                "core.rust_worker.probe_batch", side_effect=track_probe
            ), patch.object(rust_worker, "probe", side_effect=AssertionError("A WAV was probed using a separate worker")):
                catalog.run_import(db, job)
            finished = catalog.import_status(db, job)
            assert (finished["state"], finished["discovered"], finished["failures"]) == ("completed", 262, 1), finished
            assert finished["failed_items"][0]["path"] == str(broken)
            with db.get_cursor() as cursor:
                records = cursor.execute(
                    "SELECT path,file_uuid,file_size,mtime_ns FROM files WHERE project_id='default'"
                ).fetchall()
            assert len(records) == 262
            assert len(native_batches) <= 4 and sum(native_batches) == 262, native_batches
            for record in records:
                path = Path(record["path"])
                stat = path.stat()
                assert (record["file_size"], record["mtime_ns"]) == (stat.st_size, stat.st_mtime_ns)
                if str(path) in original:
                    assert original[str(path)] == record["file_uuid"]

            first = folder / "clip-000.WAV"
            with db.get_cursor() as cursor:
                cursor.execute("UPDATE files SET user_title='My clip' WHERE path=?", (str(first),))
            with wave.open(str(first), "wb") as wav:
                wav.setparams((1, 2, 44100, 0, "NONE", "not compressed"))
                wav.writeframes(b"\x01\x00" * 441)
            refresh = db.create_job("default", "metadata_refresh")
            native_batches.clear()
            with patch.object(rust_worker, "probe_batch", side_effect=track_probe), patch.object(
                rust_worker, "probe", side_effect=AssertionError("Refresh used a separate worker for a WAV")
            ):
                catalog.refresh_metadata_job(db, refresh)
            refreshed = catalog.import_status(db, refresh)
            assert (refreshed["state"], refreshed["stage"], refreshed["processed"]) == ("completed", "partial", 262)
            assert native_batches == [256, 6], native_batches
            with db.get_cursor() as cursor:
                fields = cursor.execute("SELECT sample_rate,user_title FROM files WHERE path=?", (str(first),)).fetchone()
                assert tuple(fields) == (44100, "My clip")

            later = root / "Later"
            (later / "Ignored").mkdir(parents=True)
            pending = later / "pending.wav"
            pending.write_bytes(tone.getvalue())
            (later / "Ignored" / "child.wav").write_bytes(tone.getvalue())
            interrupted = catalog.create_import(db, "default", root=str(later), recursive=False)

            def cancel_during_probe(paths):
                assert paths == [str(pending)], paths
                answer = track_probe(paths)
                db.update_job(interrupted, cancel_requested=1)
                return answer

            with patch.object(rust_worker, "probe_batch", side_effect=cancel_during_probe):
                catalog.run_import(db, interrupted)
            waiting = catalog.import_status(db, interrupted)
            assert (waiting["state"], waiting["processed"]) == ("cancelled", 0), waiting
            with db.get_cursor() as cursor:
                assert cursor.execute("SELECT 1 FROM files WHERE path=?", (str(pending),)).fetchone() is None
                queued = cursor.execute("SELECT path FROM import_directories WHERE job_id=?", (interrupted,)).fetchall()
                assert [row[0] for row in queued] == [str(later)]

            folder.rename(root / "Disconnected")
            offline = catalog.create_import(db, "default", source_id=finished["source_id"])
            catalog.run_import(db, offline)
            rescan = catalog.import_status(db, offline)
            assert (rescan["state"], rescan["stage"], rescan["failures"]) == ("completed", "partial", 1), rescan
            with db.get_cursor() as cursor:
                assert cursor.execute("SELECT COUNT(*) FROM files WHERE missing=1").fetchone()[0] == 0
    finally:
        db.close()
    print("Rust import and metadata refresh passed, including pause/resume, UUIDs, stat parity and unavailable sources.")


def check_wave_variants(executable, root):
    from core import source_metadata

    def chunk(kind, value):
        return kind + struct.pack("<I", len(value)) + value + (b"\0" if len(value) % 2 else b"")

    def variant(name, tag, width, audio, *, channels=1, mask=None, extra=b""):
        rate = 48000
        align = channels * width
        header = struct.pack("<HHIIHH", tag if mask is None else 0xfffe,
                             channels, rate, rate * align, align, width * 8)
        if mask is not None:
            header += struct.pack("<HHI", 22, width * 8, mask)
            header += struct.pack("<IHH8s", tag, 0, 16, b"\x80\0\0\xaa\0\x38\x9b\x71")
        with_audio = chunk(b"fmt ", header)
        if name in ("RF64", "BW64"):
            data = b"data" + b"\xff" * 4 + audio
            sizes = struct.pack("<QQQI", 4 + 36 + len(with_audio) + len(data) + len(extra),
                                len(audio), len(audio) // align, 0)
            output = name.encode("ascii") + b"\xff" * 4 + b"WAVE" + chunk(b"ds64", sizes) + with_audio + data + extra
        else:
            body = b"WAVE" + with_audio + chunk(b"data", audio) + extra
            output = b"RIFF" + struct.pack("<I", len(body)) + body
        path = root / f"{name}.wav"
        path.write_bytes(output)
        return path

    bext = bytearray(602)
    bext[:16] = b"Outdoor ambience"
    bext[256:260] = b"Crew"
    struct.pack_into("<QH", bext, 338, 96000, 2)
    struct.pack_into("<5h", bext, 412, -2300, 500, -100, 0x7fff, 0x7fff)
    cues = struct.pack("<7I", 1, 7, 0, 0x61746164, 0, 0, 4800)
    loops = bytes(28) + struct.pack("<8I", 1, 0, 2, 0, 100, 800, 0, 3)
    xml = (b'<BWFXML scene="B&amp;C"><TAKE>2</TAKE><MIC role="A">Left &#x4e2d;</MIC>'
           b'<MIC role="B"><![CDATA[Right <high>]]></MIC></BWFXML>')
    metadata = chunk(b"bext", bext) + chunk(b"iXML", xml) + chunk(b"cue ", cues) + chunk(b"smpl", loops)
    samples = np.arange(12000, dtype=np.float32) / 12000 * 1.6 - .8
    integers = (samples * 32767).astype("<i2").tobytes()
    inputs = [
        variant("float32", 3, 4, samples.astype("<f4").tobytes()),
        variant("float64", 3, 8, samples.astype("<f8").tobytes()),
        variant("ext-stereo", 1, 2, (np.column_stack((samples, .3 - samples)) * 32767)
                .astype("<i2").tobytes(), channels=2, mask=3),
        variant("RF64", 1, 2, integers, extra=metadata),
        variant("BW64", 1, 2, integers),
    ]
    service = AudioService(playback_cache_dir=root / "variants-cache", waveform_work_dir=root / "variants-work")
    for path in inputs:
        original = path.read_bytes()
        with patch.dict(os.environ, {"SOUNDBOT_RUST_WORKER": ""}):
            probe = service.probe(path)
            details = source_metadata._wave_details(path, len(original))
            pcm = np.concatenate(list(read_region(path, .02, 12345, 48000, probe.channels)))
            peaks = service.waveform(path) if probe.channels == 1 else None
        with patch.dict(os.environ, {"SOUNDBOT_RUST_WORKER": str(executable)}), patch(
            "core.audio_service._av.open", side_effect=AssertionError(f"Native {path.name} fell back")
        ):
            assert service.probe(path) == probe, path
            assert rust_worker.wave_details(path) == details, path
            actual_pcm = np.concatenate(list(read_region(path, .02, 12345, 48000, probe.channels)))
            np.testing.assert_array_equal(actual_pcm, pcm, err_msg=path.name)
            if peaks is not None:
                assert service.waveform(path) == peaks, path
        assert path.read_bytes() == original
    print("Native float WAV, WAVEFORMATEXTENSIBLE, RF64/BW64 and production metadata match the compatibility reader.")


def check_mix_worker(executable, root, source):
    mono = root / "mono-mix.wav"
    with wave.open(str(mono), "wb") as out:
        out.setparams((1, 3, 48000, 0, "NONE", "not compressed"))
        out.writeframes(b"".join((((index * 3101) % 50000) - 23000).to_bytes(3, "little", signed=True)
                                for index in range(24000)))
    first = Clip(source, .02, .38, offset=.013, gain=4, fade_in=.03, fade_out=.09,
                 fade_in_curve="ease_in", fade_out_curve="smooth", pan=((0, -.3), (.31, .6), (1, -1)))
    second = Clip(source, .25, .39, offset=.002, gain=3, fade_in=.02, fade_out=.01,
                  fade_in_curve="equal_power", fade_out_curve="ease_out", pan=((0, .7), (1, -.5)))
    layered = Track((first, second), gain=-3, auto_crossfade=True, crossfade_curve="equal_power",
                    crossfade_overrides=((0, 1, "ease_out"),))
    mono_track = Track((replace(first, path=mono),), channels=1, gain=10)
    simple = Track((Clip(source, 0, .35, offset=.05),))
    cases = [
        ((simple,), 48000, 2, .35, 0),
        ((layered, mono_track), 48000, 2, .72, .04001),
        ((layered, mono_track), 48000, 1, .72, .16001),
        ((replace(layered, crossfade_overrides=(), solo=True), mono_track), 48000, 2, .72, .3099),
        ((replace(layered, crossfade_overrides=((0, 1, "off"),)), replace(mono_track, mute=True)),
         48000, 2, .72, 0),
        ((replace(layered, mute=True), replace(mono_track, mute=True)), 48000, 2, .72, 0),
    ]

    def render(case):
        tracks, rate, channels, stop, start = case
        return np.concatenate(list(mix(tracks, rate, channels, stop, start=start)))

    with patch.dict(os.environ, {"SOUNDBOT_RUST_WORKER": ""}):
        baseline = [render(case) for case in cases]
        fallback = render(((simple,), 44100, 2, .35, 0))
        exports = []
        for channels, bits, track, duration in ((2, 16, simple, .35), (1, 24, mono_track, 14501 / 48000)):
            path = root / f"compat-{bits}.wav"
            write_wave(path, (track,), 48000, channels, duration, bits)
            exports.append((channels, bits, track, duration, path.read_bytes()))
    with patch.dict(os.environ, {"SOUNDBOT_RUST_WORKER": str(executable)}):
        with patch("core.editing._sum_tracks", side_effect=AssertionError("Rust mix fell back")):
            np.testing.assert_array_equal(render(cases[0]), baseline[0])
            for case, expected in zip(cases[1:], baseline[1:], strict=True):
                np.testing.assert_allclose(render(case), expected, atol=2e-7, rtol=0)
            for _ in range(10):
                blocks = mix((layered, mono_track), 48000, 2, .72)
                assert next(blocks).shape == (8192, 2)
                blocks.close()
        with patch("core.editing.pcm_bytes", side_effect=AssertionError("Rust export fell back")):
            for channels, bits, track, duration, expected in exports:
                path = root / f"rust-{bits}.wav"
                progress = []
                write_wave(path, (track,), 48000, channels, duration, bits, on_progress=progress.append)
                assert progress[-1] == round(48000 * duration)
                assert path.read_bytes() == expected
        np.testing.assert_array_equal(render(((simple,), 44100, 2, .35, 0)), fallback)
    print("Rust mixing matches timeline controls and produces byte-identical 16- and 24-bit WAV exports.")


def check_automation_workflow(executable, root, source, snapshot, asset):
    import httpx
    from fastapi.testclient import TestClient
    from mcp.shared.memory import create_client_server_memory_streams

    from core import automation_mcp
    from core.automation_security import publish_instance
    from main import INSTANCE_ID, INSTANCE_SECRET, app

    async_client = httpx.AsyncClient

    def local_client(**options):
        return async_client(transport=httpx.ASGITransport(app=app), **options)

    async def exercise(client_id, desktop_id):
        server = automation_mcp.build_server(client_id)._lowlevel_server
        async with create_client_server_memory_streams() as (client_streams, server_streams):
            task = asyncio.create_task(server.run(*server_streams, server.create_initialization_options()))
            try:
                async with ClientSession(*client_streams) as session:
                    await session.initialize()
                    assert len((await session.list_tools()).tools) == 9

                    async def call(name, **arguments):
                        reply = await session.call_tool(name, arguments)
                        assert not reply.is_error, reply
                        return reply

                    async def request(tool, **options):
                        reply = await call(tool, request=options)
                        return json.loads(reply.content[0].text)

                    async def completed(job):
                        for _ in range(100):
                            if job["state"] not in {"pending", "running"}:
                                break
                            await asyncio.sleep(.02)
                            reply = await call("get_job", job_id=job["job_id"])
                            job = json.loads(reply.content[0].text)
                        assert job["state"] == "completed", job
                        return job["result"]

                    context = json.loads((await call("get_context")).content[0].text)
                    found = await request("search_sounds", library_id="default", query="中文")
                    asset = found["files"][0]["id"]
                    assert asset == desktop_id
                    workflow_id = found["workflow_id"]
                    preview = await call("get_audio_previews", request={
                        "workflow_id": workflow_id,
                        "clips": [{"asset_id": asset, "start": .125, "duration": .25}],
                    })
                    audio = [item for item in preview.content if item.type == "audio"]
                    assert len(audio) == 1 and audio[0].mime_type == "audio/wav"
                    rendered = await completed(await request(
                        "render_mix", workflow_id=workflow_id, idempotency_key="render",
                        tracks=[{"clips": [{"file_id": asset, "offset": .125, "duration": .25}]}], bits=16,
                    ))
                    exported = await completed(await request(
                        "export_audio", workflow_id=workflow_id, result_id=rendered["result_id"],
                        directory_id=context["output_directories"][0]["id"], idempotency_key="export",
                    ))
                    native_audio = base64.b64decode(audio[0].data, validate=True)
                    assert Path(exported["path"]).read_bytes() == native_audio
                    with wave.open(io.BytesIO(native_audio)) as wav:
                        assert (wav.getnframes(), wav.getframerate(), wav.getnchannels()) == (12000, 48000, 2)
            finally:
                task.cancel()
                await asyncio.gather(task, return_exceptions=True)

    output = root / "导出"
    output.mkdir()
    profile = root / "integration"
    database = profile / "db" / "soundbot.db"
    database.parent.mkdir(parents=True)
    with closing(sqlite3.connect(snapshot)) as original, closing(sqlite3.connect(database)) as legacy:
        original.backup(legacy)
        with legacy:
            for table in ("artifacts", "jobs", "candidates", "workflows", "directories", "clients", "settings"):
                legacy.execute(f"DROP TABLE automation_{table}")
            legacy.execute("UPDATE schema_meta SET value='8' WHERE key='schema_version'")
    desktop = {"X-SoundBot-IPC": "desktop-fixture"}
    previous = source.read_bytes()
    extra_source = root / "Rust import.wav"
    extra_source.write_bytes(previous)
    with patch.dict(os.environ, {"SOUNDBOT_RUST_WORKER": str(executable), "SOUNDBOT_IPC_TOKEN": "desktop-fixture",
                                 "SOUNDBOT_REQUIRE_DESKTOP_TOKEN": "1",
                                 "SOUNDBOT_USER_DATA_DIR": str(profile)}), TestClient(app) as client, patch(
        "core.audio_service._av.open", side_effect=AssertionError("Dry WAV workflow called PyAV")
    ):
        assert client.get("/api/v1/health").json()["rust_worker"] == rust_worker.PROTOCOL
        imported = client.post("/api/v1/projects/default/imports", headers=desktop,
                               json={"file_paths": [str(source), str(extra_source)]})
        assert imported.status_code == 200, imported.text
        job = client.get(f"/api/v1/jobs/{imported.json()['job_id']}", headers=desktop).json()
        assert job["state"] == "completed", job
        added = client.get("/api/v1/projects/default/catalog", params={"q": "rust import"}, headers=desktop)
        assert len(added.json()["files"]) == 1 and added.json()["files"][0]["duration"] == .5, added.text
        real_search = rust_worker.search

        def assert_rust(*args, **kwargs):
            result = real_search(*args, **kwargs)
            assert result is not None, "Search unexpectedly used the compatibility reader"
            return result

        with patch.object(rust_worker, "search", side_effect=assert_rust):
            page = client.get("/api/v1/projects/default/catalog", params={"q": "中文"}, headers=desktop)
            assert page.status_code == 200, page.text
            assert page.json()["files"][0]["id"] == asset
            client_setup = client.post("/api/v1/automation/admin/clients", headers=desktop,
                                       json={"name": "Migration fixture", "library_ids": ["default"],
                                             "directories": [str(output)]})
            assert client_setup.status_code == 201, client_setup.text
            publish_instance(1, INSTANCE_ID, INSTANCE_SECRET)
            with patch.object(automation_mcp.httpx, "AsyncClient", new=local_client):
                asyncio.run(exercise(client_setup.json()["id"], page.json()["files"][0]["id"]))
    assert source.read_bytes() == previous
    with closing(sqlite3.connect(database.with_suffix(".db.pre-v8-to-v9.bak"))) as backup:
        assert backup.execute("SELECT value FROM schema_meta WHERE key='schema_version'").fetchone() == ("8",)
        assert backup.execute("SELECT file_uuid FROM files WHERE file_uuid=?", (asset,)).fetchone() == (asset,)
    print("v8 upgrade preserves asset identity; desktop import and search → MCP audio → render and export passed.")


async def read_stdio_audio(executable, environment, asset):
    params = StdioServerParameters(command=sys.executable, args=[__file__, str(executable), "--stdio-fixture"],
                                  env={**environment, "PYTHONDONTWRITEBYTECODE": "1"})
    async with stdio_client(params) as (read, write):
        async with ClientSession(read, write) as session:
            await session.initialize()
            result = await session.call_tool("fixture_audio", {"asset_id": asset})
            assert not result.is_error, result
            assert len(result.content) == 1 and result.content[0].type == "audio", result
            return result.content[0]


def serve_stdio_fixture(executable):
    # This test adapter exercises real SDK serialization and STDIO transport.
    # It is never bundled or registered in SoundBot's automation settings.
    server = MCPServer("SoundBot Rust fixture", log_level="ERROR")

    @server.tool(structured_output=False)
    async def fixture_audio(asset_id: str):
        result = await asyncio.create_subprocess_exec(
            executable, "--check-preview", "default", asset_id, "0.125", "0.25",
            stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE)
        stdout, _ = await result.communicate()
        if result.returncode:
            raise ValueError("Fixture WAV unavailable")
        return CallToolResult(content=[AudioContent.model_validate_json(stdout)])

    server.run(transport="stdio")


def check_live_assistant(request, header):
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
    from threading import Thread

    calls = []

    class Provider(BaseHTTPRequestHandler):
        def send_fixture(self, kind, value):
            self.send_response(200)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(value)))
            self.end_headers()
            self.wfile.write(value)

        def do_GET(self):
            calls.append((self.path, self.headers.get("Authorization")))
            self.send_fixture("application/json", b'{"data":[{"id":"fixture"}]}')

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            calls.append((self.path, self.headers.get("Authorization"), body["stream"]))
            content = '{"type":"chat"}' if body["max_tokens"] == 256 else "已连通音效助手"
            event = json.dumps({"choices": [{"delta": {"content": content}}]}, ensure_ascii=False)
            self.send_fixture("text/event-stream", f"data: {event}\n\ndata: [DONE]\n\n".encode("utf-8"))

        def log_message(self, *args):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Provider) as provider:
        listener = Thread(target=provider.serve_forever, daemon=True)
        listener.start()
        try:
            config = {"llm_provider": "custom", "embedding_provider": "default", "llm_config": {
                "base_url": f"http://127.0.0.1:{provider.server_port}/v1", "model": "fixture", "api_key": "fixture-key",
            }}
            with request("ai/config/test", header, config) as response:
                assert json.load(response)["models"] == ["fixture"]
            with request("ai/config", header, config) as response:
                assert json.load(response)["success"]
            with request("ai/chat", header, {"message": "你好", "locale": "zh-CN", "project_id": "default"}) as response:
                assert response.headers.get_content_type() == "text/event-stream"
                data = response.read().decode("utf-8")
                assert any(json.loads(line[6:]).get("content") == "已连通音效助手"
                           for line in data.splitlines() if line.startswith("data: {")), data
                assert "data: [DONE]" in data
            assert calls == [("/v1/models", "Bearer fixture-key"),
                             ("/v1/chat/completions", "Bearer fixture-key", True),
                             ("/v1/chat/completions", "Bearer fixture-key", True)]
        finally:
            provider.shutdown()
            listener.join(timeout=2)
    print("Rust assistant completed model discovery and streamed-provider chat.")


def check_live_audiomesh(request, header, directory, library_asset):
    from hashlib import sha256
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
    from threading import Thread
    from urllib.parse import quote

    source = directory / "aapi-source.wav"
    generate_tone(source)
    wave_data = source.read_bytes()
    digest = sha256(wave_data).hexdigest()
    unit, bank, session_id, project_id, upload = [str(uuid.uuid4()) for _ in range(5)]
    source_ids = [str(uuid.uuid4()) for _ in range(101)]
    revision = 3
    media_edits = []
    pages = []
    new_asset = str(uuid.uuid4())
    committed = False
    reject_refresh = False
    require_bank = False
    token = "a" * 64

    class Studio(BaseHTTPRequestHandler):
        def send_fixture(self, value, mime="application/json"):
            data = value if isinstance(value, bytes) else json.dumps(value).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_POST(self):
            nonlocal committed, reject_refresh, revision
            assert self.headers["Authorization"] == f"Bearer {token}"
            data = self.rfile.read(int(self.headers["Content-Length"]))
            if self.path == "/aapi/v1/media":
                assert self.headers.get("X-AudioMesh-Filename") == "soundbot.wav"
                assert data[:4] == b"RIFF"
                self.send_fixture({"uploadId": upload, "sourceHash": sha256(data).hexdigest()})
                return
            body = json.loads(data)
            if self.path == "/aapi/v1/media/read":
                assert body == {"assetId": source_ids[-1], "expectedSourceHash": digest}
                self.send_fixture(wave_data, "audio/wav")
                return
            method, params = body["method"], body["params"]
            if method == "api.discover":
                result = {"version": 1, "mediaRead": "/aapi/v1/media/read", "write": True}
            elif method == "project.get":
                result = {"sessionId": session_id, "projectId": project_id, "name": "AudioMesh",
                          "revision": revision}
            elif method == "object.list":
                if reject_refresh:
                    self.send_fixture({"jsonrpc": "2.0", "id": body["id"],
                                       "error": {"code": -32000, "data": {"code": "AAPI_BUSY"}}})
                    return
                kind = params["kind"]
                if kind == "workUnits":
                    items = [{"uuid": unit, "name": "Foley", "object": {"objects": source_ids}}]
                elif kind == "banks":
                    items = [{"uuid": bank, "name": "Gameplay"}]
                else:
                    assert kind == "assets"
                    items = [{"uuid": asset, "name": f"Source {index}", "workUnitId": unit, "object": {
                        "sourceHash": digest, "sampleRateHz": 48000, "channels": 2,
                    }} for index, asset in enumerate(source_ids)]
                    if committed:
                        items.append({"uuid": new_asset, "name": "Footsteps_2", "workUnitId": unit, "object": {
                            "sourceHash": digest, "sampleRateHz": 48000, "channels": 2,
                        }})
                offset = params.get("cursor", {}).get("offset", 0)
                pages.append((kind, offset))
                next_offset = offset + 100
                result = {"revision": revision, "items": items[offset:next_offset],
                          "nextCursor": {"revision": revision, "offset": next_offset} if next_offset < len(items) else None}
            elif method == "edit.apply":
                assert params["sessionId"] == session_id and params["revision"] == revision
                op = params["operations"][0]
                if require_bank and op["type"] == "media.import" and "bankId" not in op:
                    self.send_fixture({"jsonrpc": "2.0", "id": body["id"],
                                       "error": {"code": -32000, "data": {"code": "BANK_REQUIRED"}}})
                    return
                media_edits.extend(params["operations"])
                reject_refresh = committed
                committed = True
                revision += 1
                result = {"revision": revision, "results": [{"kind": "assets", "uuid": new_asset}]}
            else:
                raise AssertionError(method)
            self.send_fixture({"jsonrpc": "2.0", "id": body["id"], "result": result})

        def log_message(self, *args):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Studio) as studio:
        listener = Thread(target=studio.serve_forever, daemon=True)
        listener.start()
        try:
            with request("middleware/connect", header, {
                "host": "audiomesh", "url": f"http://127.0.0.1:{studio.server_port}/aapi/v1", "access_token": token,
            }) as response:
                project = json.load(response)
            assert project["objects"]["Foley"]["id"] == unit
            assert len(project["sources"]) == 102 and ("assets", 100) in pages
            assert {item["path"].split("/")[0] for item in project["sources"]} == {"Foley"}
            with request(f"middleware/sources/{source_ids[-1]}/select", header, {}) as response:
                target = json.load(response)
            with request(f"middleware/selection/{target['token']}/waveform", header) as response:
                assert json.load(response)["peaks"]
            with request(f"middleware/sources/{quote('new:' + unit, safe='')}/select", header, {}) as response:
                target = json.load(response)
            with request("middleware/refresh", header, {}) as response:
                assert json.load(response)["objects"]["Foley"]["id"] == unit
            draft = {
                "project_id": "default", "token": target["token"], "delivery_name": "Footsteps",
                "tracks": [{"clips": [{"file_id": library_asset, "duration": .25}]}],
            }
            from urllib.error import HTTPError
            with request("middleware/deliver", header, draft) as response:
                delivery = json.load(response)
                assert delivery["revision"] == revision
                assert delivery["asset_id"] == new_asset and delivery["name"] == "Footsteps_2"
                assert any(item["id"] == new_asset and item["path"] == "Foley/Footsteps_2"
                           for item in delivery["connection"]["sources"])
            assert media_edits == [{"type": "media.import", "displayName": "Footsteps", "workUnitId": unit,
                                    "uploadId": upload}]
            try:
                request("middleware/deliver", header, draft)
            except HTTPError as error:
                assert json.load(error)["code"] == "SESSION_REVOKED"
            else:
                raise AssertionError("The old target must not allow a second committed delivery")
            require_bank = True
            with request(f"middleware/sources/{quote('new:' + unit, safe='')}/select", header, {}) as response:
                target = json.load(response)
            with request("middleware/deliver", header, {**draft, "token": target["token"]}) as response:
                assert json.load(response)["refresh_required"] is True
            assert len(media_edits) == 2 and media_edits[-1]["bankId"] == bank
        finally:
            studio.shutdown()
            listener.join(timeout=2)
    print("AudioMesh AAPI verified object cursor pagination, work-unit hierarchy, source audio and targeted delivery.")


def loopback(executable, environment, asset, *, native=False):
    """Opt-in for a machine allowed to bind loopback sockets."""
    from urllib.error import HTTPError
    from urllib.request import Request, urlopen

    header = {"X-SoundBot-IPC": "desktop-fixture"}
    command = [executable, "--native-service"] if native else [executable]
    with subprocess.Popen(command, env={**environment, "SOUNDBOT_IPC_TOKEN": header["X-SoundBot-IPC"]},
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8") as process:
        try:
            line = process.stdout.readline().strip()
            assert line.startswith("BOUND_PORT="), line
            origin = f"http://127.0.0.1:{int(line.split('=', 1)[1])}"

            def request(path, headers=None, body=None):
                data = json.dumps(body).encode("utf-8") if body is not None else None
                headers = {**(headers or {}), **({"Content-Type": "application/json"} if data else {})}
                return urlopen(Request(f"{origin}/api/v1/{path}", headers=headers, data=data), timeout=5)

            with request("health") as response:
                if native:
                    runtime = "rust-native" if executable.with_name("rust-native.json").is_file() else "rust-native-preview"
                else:
                    runtime = "rust-probe"
                assert json.load(response)["runtime"] == runtime
            try:
                request("projects")
            except HTTPError as error:
                assert error.code == 403
            else:
                raise AssertionError("Missing desktop authorization")
            with request("projects/default/catalog?q=metal&limit=1", header) as response:
                first = json.load(response)
                assert isinstance(first["next_cursor"], list) and len(first["files"]) == 1
            from urllib.parse import urlencode
            query = urlencode({"q": "metal", "limit": "1", "cursor": json.dumps(first["next_cursor"])})
            with request(f"projects/default/catalog?{query}", header) as response:
                second = json.load(response)
                assert second["files"][0]["id"] != first["files"][0]["id"]
                assert second["next_cursor"] is None
            with request(f"files/{asset}/stream?project_id=default&duration=0.25", header) as response:
                assert response.headers.get_content_type() == "audio/wav"
                assert response.read(4) == b"RIFF"
            if native:
                output = Path(environment["SOUNDBOT_USER_DATA_DIR"]) / "native-stdio-exports"
                output.mkdir()
                with request("automation/admin/clients", header, {
                    "name": "Native stdio fixture", "library_ids": ["default"], "directories": [str(output)],
                }) as response:
                    assert response.status == 201
                    client_id = json.load(response)["id"]
                asyncio.run(check_native_live_stdio(executable, environment, client_id, asset))
                check_live_assistant(request, header)
                check_live_audiomesh(request, header, output, asset)
        finally:
            process.stdin.close()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                raise
        assert process.returncode == 0


def loopback_integrated(executable, root):
    from urllib.request import Request, urlopen

    profile = root / "desktop-profile"
    log = root / "integrated-backend.log"
    token = "desktop-fixture"
    environment = {**os.environ, "SOUNDBOT_RUST_WORKER": str(executable),
                   "SOUNDBOT_USER_DATA_DIR": str(profile), "SOUNDBOT_PORT": "0",
                   "SOUNDBOT_MANAGED_BACKEND": "1", "SOUNDBOT_IPC_TOKEN": token,
                   "SOUNDBOT_REQUIRE_DESKTOP_TOKEN": "1", "PYTHONUNBUFFERED": "1"}
    with log.open("wb") as output, subprocess.Popen(
        [sys.executable, str(ROOT / "backend/main.py")], env=environment, stdin=subprocess.PIPE,
        stdout=output, stderr=subprocess.STDOUT,
    ) as process:
        try:
            deadline = time.monotonic() + 25
            while time.monotonic() < deadline and process.poll() is None:
                contents = log.read_text(encoding="utf-8", errors="replace")
                port = next((line.split("BOUND_PORT=", 1)[1] for line in contents.splitlines()
                             if "BOUND_PORT=" in line), "")
                if port.isdigit():
                    endpoint = f"http://127.0.0.1:{port}/api/v1"
                    try:
                        with urlopen(endpoint + "/health", timeout=1) as response:
                            assert json.load(response)["rust_worker"] == rust_worker.PROTOCOL
                        with urlopen(Request(endpoint + "/projects/default/catalog",
                                             headers={"X-SoundBot-IPC": token}), timeout=2) as response:
                            assert json.load(response)["files"] == []
                        break
                    except OSError:
                        pass
                time.sleep(.05)
            else:
                raise AssertionError(log.read_text(encoding="utf-8", errors="replace"))
        finally:
            process.stdin.close()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                raise
        assert process.returncode == 0, log.read_text(encoding="utf-8", errors="replace")
    profile.rename(root / "closed-desktop-profile")
    print("Integrated startup, bound port, health and graceful parent-pipe shutdown passed.")


def _close_soundbot_loggers():
    for name in ("soundbot", ""):
        log = logging.getLogger(name)
        for handler in list(log.handlers):
            log.removeHandler(handler)
            try:
                handler.flush()
                handler.close()
            except OSError:
                pass


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--loopback", action="store_true")
    parser.add_argument("--cargo", help="Run in-process HTTP contract tests with this cargo executable")
    parser.add_argument("--fixture-dir", type=Path, help="Create and keep a synthetic fixture in this new directory")
    parser.add_argument("--stdio-fixture", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.stdio_fixture:
        serve_stdio_fixture(args.executable.resolve())
        return
    verify_loopback = loopback if args.loopback else None
    if args.fixture_dir:
        fixture = args.fixture_dir.resolve()
        fixture.mkdir()
        try:
            check(args.executable.resolve(), fixture, verify_loopback, args.cargo)
        finally:
            _close_soundbot_loggers()
    else:
        with tempfile.TemporaryDirectory(prefix="soundbot-rust-contract-") as tmp:
            try:
                check(args.executable.resolve(), Path(tmp), verify_loopback, args.cargo)
            finally:
                _close_soundbot_loggers()


if __name__ == "__main__":
    main()
