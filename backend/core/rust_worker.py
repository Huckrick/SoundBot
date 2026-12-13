"""Process boundary for Rust catalog, import and audio operations."""

from __future__ import annotations

import json
import logging
import os
import subprocess
import sys
import threading
from contextlib import contextmanager
from pathlib import Path

import numpy as np

PROTOCOL = "soundbot-worker/1"
PCM_BLOCK = 8192
_logger = logging.getLogger(__name__)
_catalog_slots = threading.BoundedSemaphore(4)
_pcm_slots = threading.BoundedSemaphore(8)
_scan_slots = threading.BoundedSemaphore(4)


def _command(executable, *arguments):
    env = {key: value for key, value in os.environ.items()
           if not key.upper().startswith("SOUNDBOT_") and not any(
               word in key.upper() for word in ("KEY", "TOKEN", "SECRET", "PASSWORD", "PROXY", "COOKIE", "AUTHORIZATION")
           )}
    flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
    if os.name == "nt" and arguments[0] == "--worker-catalog":
        configured = os.environ.get("SOUNDBOT_SQLITE_DLL")
        runtime = Path(getattr(sys, "_MEIPASS", Path(sys.base_prefix) / "DLLs"))
        sqlite = Path(configured) if configured else Path(executable).with_name("sqlite3.dll")
        if not configured and not sqlite.is_file():
            sqlite = runtime / "sqlite3.dll"
        if sqlite.is_absolute() and sqlite.is_file():
            env["SOUNDBOT_SQLITE_DLL"] = str(sqlite)
    return [executable, *arguments], {"env": env, "creationflags": flags, "stderr": subprocess.DEVNULL}


def _executable():
    value = os.environ.get("SOUNDBOT_RUST_WORKER")
    return value if value and Path(value).is_absolute() else None


def verify(database=None):
    if not os.environ.get("SOUNDBOT_RUST_WORKER"):
        return None
    executable = _executable()
    if not executable:
        raise RuntimeError("SOUNDBOT_RUST_WORKER must be an absolute path")
    command, options = _command(executable, "--worker-version")
    result = subprocess.check_output(command, **options, timeout=5, stdin=subprocess.DEVNULL)
    if result.strip() != PROTOCOL.encode("ascii"):
        raise RuntimeError("SoundBot and the Rust worker use different protocol versions")
    if database is not None and search(
        database, "default", '"soundbot-worker-check"', None, 0, limit=1, include_total=False,
    ) is None:
        raise RuntimeError("The Rust worker could not read the SoundBot catalog")
    return PROTOCOL


def search(database, project, expression, file_id, offset, **search):
    if not 1 <= search["limit"] <= 200:
        return None
    result = _catalog_call(database, {
        "project": project, "expression": expression, "file_id": file_id,
        "offset": offset, "search": search,
    })
    if result is None:
        return None
    try:
        for item in result["files"]:
            item["format"] = item["format"] or Path(item["path"]).suffix[1:].lower()
        return result
    except (KeyError, TypeError):
        _logger.debug("Invalid Rust catalog page", exc_info=True)
        return None


def catalog_view(database, project, view, **parameters):
    return _catalog_call(database, {"project": project, "view": view, **parameters})


def _catalog_call(database, request):
    executable = _executable()
    if (not executable or database._get_connection().in_transaction
            or not _catalog_slots.acquire(blocking=False)):
        return None
    try:
        command, options = _command(executable, "--worker-catalog", os.path.abspath(database.db_path))
        data = json.dumps(request, allow_nan=False).encode("utf-8")
        output = subprocess.check_output(command, **options, input=data, timeout=4)
        return json.loads(output)
    except (OSError, subprocess.SubprocessError, ValueError, TypeError):
        _logger.debug("Rust catalog query unavailable, using compatibility reader", exc_info=True)
        return None
    finally:
        _catalog_slots.release()


@contextmanager
def scan_directory(directory, recursive):
    executable = _executable()
    if not executable or not _scan_slots.acquire(blocking=False):
        yield None
        return
    process = None
    try:
        command, options = _command(executable, "--worker-scan", directory, "recursive" if recursive else "flat")
        try:
            process = subprocess.Popen(command, **options, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
        except OSError:
            yield None
            return
        with process.stdout as output:
            if output.readline(16) != b"READY\n":
                yield None
                return
            yield _scan_batches(process, output)
    finally:
        try:
            if process is not None and process.poll() is None:
                process.kill()
                process.wait()
        finally:
            _scan_slots.release()


def _scan_batches(process, output):
    while line := output.readline(16 * 1024 * 1024):
        try:
            batch = json.loads(line)
        except ValueError as error:
            raise OSError("无法读取 Rust 导入扫描结果") from error
        if not isinstance(batch, list) or len(batch) > 256:
            raise OSError("无效的 Rust 导入扫描结果")
        yield batch
    try:
        if process.wait(timeout=5) != 0:
            raise OSError("Rust 导入扫描意外中断")
    except subprocess.TimeoutExpired as error:
        raise OSError("Rust 导入扫描未结束") from error


def probe_batch(paths):
    executable = _executable()
    if not executable or not paths or not _pcm_slots.acquire(blocking=False):
        return None
    try:
        command, options = _command(executable, "--worker-probe-batch")
        request = json.dumps(paths, ensure_ascii=False).encode("utf-8")
        if len(request) > 512 * 1024:
            return None
        result = json.loads(subprocess.check_output(command, **options, input=request, timeout=8))
        if isinstance(result, list) and len(result) == len(paths):
            return result
    except (OSError, subprocess.SubprocessError, ValueError):
        _logger.debug("Rust batch audio probe unavailable", exc_info=True)
    finally:
        _pcm_slots.release()
    return None


def _wav_info(path, mode, *arguments):
    executable = _executable()
    if not executable or path.suffix.lower() != ".wav" or not _pcm_slots.acquire(blocking=False):
        return None
    try:
        command, options = _command(executable, mode, path, *arguments)
        output = subprocess.check_output(command, **options, timeout=5, stdin=subprocess.DEVNULL)
        return json.loads(output)
    except (OSError, subprocess.SubprocessError, ValueError):
        _logger.debug("Rust WAV metadata unavailable, using compatibility decoder", exc_info=True)
        return None
    finally:
        _pcm_slots.release()
    return None


def waveform(path, count):
    result = _wav_info(path, "--worker-waveform", str(count))
    if result is not None and len(result["peaks"]) == count and result["sample_rate"] > 0:
        return result
    return None


def probe(path):
    return _wav_info(path, "--worker-probe")


def wave_details(path):
    return _wav_info(path, "--worker-wave-details")


def read_pcm(path, offset, frames, rate, channels):
    """Return a generator. Its return value says whether Rust accepted the source."""
    executable = _executable()
    if (not executable or channels not in (1, 2) or frames <= 0 or offset < 0
            or Path(path).suffix.lower() != ".wav"):
        return False
    args = ("--worker-pcm", os.fspath(path), str(round(offset * rate)), str(frames), str(rate), str(channels))
    return (yield from _stream_pcm(executable, args, frames, channels))


def mix_pcm(tracks, rate, channels, origin, stop, *, bits=None):
    executable = _executable()
    if (not executable or channels not in (1, 2) or origin < 0 or stop <= origin or bits not in (None, 16, 24)
            or any(track.effects or any(clip.effects for clip in track.clips) for track in tracks)):
        return False

    def clip_plan(clip):
        start = round(clip.start * rate)
        # Match the compatibility path's single rounding after adding the
        # preview's timeline offset to the source offset.
        source_start = round((clip.offset + max(0, origin - start) / rate) * rate)
        return {
            "path": str(Path(clip.path).expanduser().resolve()),
            "start": start,
            "frames": round(clip.duration * rate),
            "source_start": source_start,
            "gain": 10 ** (clip.gain / 20),
            "fade_in": round(clip.fade_in * rate) if clip.fade_in else None,
            "fade_out": round(clip.fade_out * rate) if clip.fade_out else None,
            "fade_in_curve": clip.fade_in_curve,
            "fade_out_curve": clip.fade_out_curve,
            "pan": clip.pan,
        }

    try:
        plans = [{
            "clips": [clip_plan(clip) for clip in track.clips],
            "gain": 10 ** (track.gain / 20),
            "channels": track.channels,
            "auto_crossfade": track.auto_crossfade,
            "crossfade_curve": track.crossfade_curve,
            "crossfade_overrides": track.crossfade_overrides,
        } for track in tracks]
        request = json.dumps({"rate": rate, "channels": channels, "start": origin,
                              "frames": stop - origin, "tracks": plans, "bits": bits}, allow_nan=False).encode("utf-8")
    except (OSError, RuntimeError, ValueError):
        return False
    if len(request) > 512 * 1024:
        return False
    return (yield from _stream_pcm(executable, ("--worker-mix",), stop - origin, channels, request, bits=bits))


def _stream_pcm(executable, arguments, frames, channels, request=None, *, bits=None):
    if not _pcm_slots.acquire(blocking=False):
        return False
    process = None
    try:
        command, options = _command(executable, *arguments)
        try:
            process = subprocess.Popen(command, **options,
                                       stdin=subprocess.DEVNULL if request is None else subprocess.PIPE,
                                       stdout=subprocess.PIPE)
        except OSError:
            _logger.debug("Rust PCM worker unavailable, using compatibility decoder", exc_info=True)
            return False
        with process.stdout as output:
            if request is not None:
                try:
                    with process.stdin as input_stream:
                        input_stream.write(request)
                except BrokenPipeError:
                    return False
            if output.read(1) != b"\x01":
                return False
            width = bits // 8 if bits else 4
            for position in range(0, frames, PCM_BLOCK):
                count = min(frames - position, PCM_BLOCK)
                size = count * channels * width
                data = output.read(size)
                if len(data) != size:
                    raise ValueError("Rust PCM worker ended before the requested region")
                if position + count == frames:
                    try:
                        status = process.wait(timeout=5)
                    except subprocess.TimeoutExpired as error:
                        raise ValueError("Rust PCM worker did not finish the requested region") from error
                    if status != 0:
                        raise ValueError("Rust PCM worker could not decode the requested region")
                yield data if bits else np.frombuffer(data, dtype="<f4").reshape(count, channels).copy()
        return True
    finally:
        if process is not None and process.poll() is None:
            process.kill()
            process.wait()
        _pcm_slots.release()
