"""SQLite catalog, keyword search, and resumable, metadata-only imports."""

from __future__ import annotations

import json
import logging
import os
import re
import sqlite3
import threading
import unicodedata
from concurrent.futures import ThreadPoolExecutor
from functools import lru_cache
from itertools import islice
from pathlib import Path
from time import perf_counter
from typing import NamedTuple
from uuid import uuid4

from core.database import canonicalize_path, canonical_path_is_within
from core.filename_categories import filename_category
from core import rust_worker

BATCH_SIZE = 256
_UNPROBED = object()
_WRITE_LOCK = threading.RLock()
_CJK = re.compile(r"[\u3400-\u9fff]+")
_WORDS = re.compile(r"[^\W_]+", re.UNICODE)
_SORTS = {
    "newest": ("f.id", "DESC"),
    "name": ("f.filename COLLATE NOCASE", "ASC"),
    "name_desc": ("f.filename COLLATE NOCASE", "DESC"),
    "duration": ("f.duration", "ASC"),
    "duration_desc": ("f.duration", "DESC"),
    "folder": ("soundbot_parent(f.canonical_path)", "ASC"),
}

_SCHEMA = (
    """CREATE TABLE IF NOT EXISTS library_sources (
        id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        path TEXT NOT NULL, canonical_path TEXT NOT NULL, recursive INTEGER NOT NULL DEFAULT 1,
        UNIQUE(project_id, canonical_path))""",
    """CREATE TABLE IF NOT EXISTS source_files (
        source_id TEXT NOT NULL REFERENCES library_sources(id) ON DELETE CASCADE,
        file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
        scan_id TEXT NOT NULL, PRIMARY KEY(source_id, file_id))""",
    "CREATE INDEX IF NOT EXISTS idx_source_files_file ON source_files(file_id)",
    """CREATE TABLE IF NOT EXISTS library_exclusions (
        project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        canonical_path TEXT NOT NULL, PRIMARY KEY(project_id, canonical_path))""",
    """CREATE TABLE IF NOT EXISTS library_group_files (
        folder_id TEXT NOT NULL REFERENCES user_folders(id) ON DELETE CASCADE,
        file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
        PRIMARY KEY(folder_id, file_id))""",
    """CREATE TABLE IF NOT EXISTS catalog_imports (
        job_id TEXT PRIMARY KEY REFERENCES jobs(id) ON DELETE CASCADE,
        source_id TEXT REFERENCES library_sources(id) ON DELETE CASCADE,
        files_json TEXT NOT NULL DEFAULT '[]', discovered INTEGER NOT NULL DEFAULT 0,
        imported INTEGER NOT NULL DEFAULT 0, unchanged INTEGER NOT NULL DEFAULT 0,
        failures INTEGER NOT NULL DEFAULT 0, incomplete INTEGER NOT NULL DEFAULT 0)""",
    """CREATE TABLE IF NOT EXISTS import_directories (
        id INTEGER PRIMARY KEY, job_id TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
        path TEXT NOT NULL, UNIQUE(job_id, path))""",
    "CREATE INDEX IF NOT EXISTS idx_import_directories_job ON import_directories(job_id, id)",
    """CREATE TABLE IF NOT EXISTS import_failures (
        job_id TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
        path TEXT NOT NULL, message TEXT NOT NULL, PRIMARY KEY(job_id, path))""",
    """CREATE VIRTUAL TABLE IF NOT EXISTS library_search USING fts5(
        name, description, keywords, tags, ucs, library, path, prefix='2 3')""",
)

_COLUMNS = {
    "title": "TEXT NOT NULL DEFAULT ''",
    "description": "TEXT NOT NULL DEFAULT ''",
    "user_title": "TEXT",
    "user_description": "TEXT",
    "keywords": "TEXT NOT NULL DEFAULT ''",
    "library_name": "TEXT NOT NULL DEFAULT ''",
    "ucs": "TEXT NOT NULL DEFAULT ''",
    "format": "TEXT NOT NULL DEFAULT ''",
    "mtime_ns": "INTEGER",
    "favorite": "INTEGER NOT NULL DEFAULT 0",
    "missing": "INTEGER NOT NULL DEFAULT 0",
    "probe_error": "TEXT",
}

_SEARCH_COLUMNS = "rowid, name, description, keywords, tags, ucs, library, path"
_SEARCH_VALUES = (
    "r.id, soundbot_terms(r.filename || ' ' || COALESCE(r.user_title, r.title)), "
    "soundbot_terms(COALESCE(r.user_description, r.description)), "
    "soundbot_terms(r.keywords), soundbot_terms(r.tags), soundbot_terms(r.ucs), "
    "soundbot_terms(r.library_name), soundbot_terms(r.path)"
)


def search_terms(value: str) -> str:
    text = unicodedata.normalize("NFKC", value or "").casefold()
    words = _WORDS.findall(text)
    for segment in _CJK.findall(text):
        words.extend(segment)
        words.extend(segment[i:i + 2] for i in range(len(segment) - 1))
    return " ".join(dict.fromkeys(words))


def configure_connection(connection):
    connection.create_function("soundbot_terms", 1, search_terms, deterministic=True)
    connection.create_function("soundbot_extension", 1, lambda value: Path(value).suffix[1:].casefold(), deterministic=True)
    connection.create_function("soundbot_parent", 1, lambda value: value.rsplit("/", 1)[0] or "/", deterministic=True)
    connection.create_function("soundbot_filename_category", 1, filename_category, deterministic=True)


def migrate_filename_categories(cursor):
    cursor.execute("""CREATE INDEX idx_files_library_filename_category
        ON files(project_id, soundbot_filename_category(filename))""")


def migrate_tag_folders(cursor):
    cursor.execute("""CREATE TABLE library_tag_folders (
        project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        id TEXT NOT NULL,
        name TEXT NOT NULL,
        name_key TEXT NOT NULL,
        PRIMARY KEY(project_id, id),
        UNIQUE(project_id, name_key)
    )""")
    cursor.execute("""CREATE TABLE library_tag_folder_tags (
        project_id TEXT NOT NULL,
        tag TEXT NOT NULL,
        folder_id TEXT NOT NULL,
        PRIMARY KEY(project_id, tag),
        FOREIGN KEY(project_id, folder_id) REFERENCES library_tag_folders(project_id, id) ON DELETE CASCADE
    )""")
    cursor.execute("CREATE INDEX idx_library_tag_folder ON library_tag_folder_tags(project_id, folder_id)")


def migrate(cursor):
    for name, definition in _COLUMNS.items():
        cursor.execute(f"ALTER TABLE files ADD COLUMN {name} {definition}")
    cursor.execute("UPDATE files SET format=soundbot_extension(filename)")
    for statement in _SCHEMA:
        cursor.execute(statement)
    cursor.execute("CREATE INDEX idx_files_library_name ON files(project_id, filename COLLATE NOCASE, id)")
    cursor.execute("CREATE INDEX idx_files_library_duration ON files(project_id, duration, id)")
    cursor.execute("CREATE INDEX idx_files_library_parent ON files(project_id, soundbot_parent(canonical_path), id)")
    cursor.execute("CREATE INDEX idx_files_library_ucs ON files(project_id, ucs)")
    cursor.execute("CREATE INDEX idx_files_library_favorite ON files(project_id, favorite, id)")
    fields = "title, description, user_title, user_description, keywords, ucs, library_name"
    values = _SEARCH_VALUES.replace("r.", "new.")
    cursor.execute(f"""CREATE TRIGGER library_search_insert AFTER INSERT ON files BEGIN
        INSERT INTO library_search({_SEARCH_COLUMNS}) VALUES ({values});
        END""")
    cursor.execute(f"""CREATE TRIGGER library_search_update
        AFTER UPDATE OF filename, path, tags, {fields} ON files
        WHEN old.filename IS NOT new.filename OR old.path IS NOT new.path
          OR old.tags IS NOT new.tags OR old.title IS NOT new.title
          OR old.description IS NOT new.description OR old.keywords IS NOT new.keywords
          OR old.user_title IS NOT new.user_title OR old.user_description IS NOT new.user_description
          OR old.ucs IS NOT new.ucs OR old.library_name IS NOT new.library_name
        BEGIN
        DELETE FROM library_search WHERE rowid=old.id;
        INSERT INTO library_search({_SEARCH_COLUMNS}) VALUES ({values});
        END""")
    cursor.execute("""CREATE TRIGGER library_search_delete AFTER DELETE ON files BEGIN
        DELETE FROM library_search WHERE rowid=old.id;
        END""")
    rebuild_keywords(cursor)
    for mapping in cursor.execute("SELECT * FROM imported_folder_mappings").fetchall():
        key = canonicalize_path(mapping["folder_path"])
        if not key:
            continue
        cursor.execute(
            """INSERT OR IGNORE INTO library_sources(id, project_id, path, canonical_path)
            VALUES (?, ?, ?, ?)""",
            (uuid4().hex, mapping["project_id"], mapping["folder_path"], key),
        )
        source = cursor.execute(
            "SELECT id FROM library_sources WHERE project_id=? AND canonical_path=?",
            (mapping["project_id"], key),
        ).fetchone()
        lo, hi = path_bounds(key)
        cursor.execute(
            """INSERT OR IGNORE INTO source_files SELECT ?, id, '' FROM files
            WHERE project_id=? AND canonical_path>=? AND canonical_path<?""",
            (source["id"], mapping["project_id"], lo, hi),
        )
        if mapping["user_folder_id"]:
            cursor.execute(
                """INSERT OR IGNORE INTO library_group_files
                SELECT ?, file_id FROM source_files WHERE source_id=?""",
                (mapping["user_folder_id"], source["id"]),
            )


def rebuild_keywords(cursor, project_id=None):
    if project_id is None:
        cursor.execute("DELETE FROM library_search")
        cursor.execute(f"INSERT INTO library_search({_SEARCH_COLUMNS}) SELECT {_SEARCH_VALUES} FROM files r")
    else:
        cursor.execute("DELETE FROM library_search WHERE rowid IN (SELECT id FROM files WHERE project_id=?)",
                       (project_id,))
        cursor.execute(f"INSERT INTO library_search({_SEARCH_COLUMNS}) SELECT {_SEARCH_VALUES} FROM files r WHERE project_id=?",
                       (project_id,))


def migrate_source_ownership(cursor):
    """Keep loose files and recover explicit imports recorded by existing jobs."""
    cursor.execute("ALTER TABLE files ADD COLUMN imported_individually INTEGER NOT NULL DEFAULT 1")
    cursor.execute("UPDATE files SET imported_individually=0 WHERE id IN (SELECT file_id FROM source_files)")
    explicit = cursor.connection.execute("""SELECT j.project_id, item.value
        FROM catalog_imports i JOIN jobs j ON j.id=i.job_id
        JOIN json_each(i.files_json) item ON item.key<i.discovered
        WHERE i.source_id IS NULL AND NOT EXISTS (
            SELECT 1 FROM import_failures WHERE job_id=i.job_id AND path=item.value
        )""")
    cursor.executemany("""UPDATE files SET imported_individually=1
        WHERE project_id=? AND canonical_path=? AND imported_individually=0""",
        ((project_id, canonicalize_path(path)) for project_id, path in explicit))


def path_bounds(path):
    prefix = path.rstrip("/") + "/"
    return prefix, prefix[:-1] + "0"


def migrate_folder_exclusions(cursor):
    cursor.execute("""CREATE TABLE IF NOT EXISTS library_excluded_folders (
        project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        canonical_path TEXT NOT NULL, PRIMARY KEY (project_id, canonical_path))""")


def _excluded_folder_prefixes(cursor, project_id, source_root):
    prefixes = []
    for (excluded,) in cursor.execute("SELECT canonical_path FROM library_excluded_folders WHERE project_id=?",
                                      (project_id,)):
        prefix, _ = path_bounds(excluded)
        # Explicitly registering a deeper source can opt into just that subtree.
        if source_root != excluded and source_root.startswith(prefix):
            continue
        prefixes.append(prefix)
    return tuple(prefixes)


def is_indexed_path(cursor, path):
    return bool(cursor.execute("""SELECT EXISTS (SELECT 1 FROM projects p WHERE EXISTS (
        SELECT 1 FROM files f WHERE f.project_id=p.id AND f.canonical_path=?
    ))""", (canonicalize_path(path),)).fetchone()[0])


@lru_cache(maxsize=1)
def _ucs_processor():
    from core.ucs_keywords import UCSKeywordProcessor
    return UCSKeywordProcessor()


@lru_cache(maxsize=512)
def _search_expression(query):
    def expression(text):
        parts = []
        for word in _WORDS.findall(unicodedata.normalize("NFKC", text).casefold()):
            if _CJK.fullmatch(word):
                terms = [word] if len(word) <= 2 else [word[i:i + 2] for i in range(len(word) - 1)]
                parts.extend(f'"{term}"' for term in terms)
            else:
                parts.append(f'"{word}"*')
        return " AND ".join(parts)

    normalized = unicodedata.normalize("NFKC", query)
    expanded = _ucs_processor().expand_query_with_tokenization(normalized) if _CJK.search(normalized) else []
    expressions = dict.fromkeys(filter(None, (expression(value) for value in [normalized, *expanded[:12]])))
    return " OR ".join(f"({item})" for item in expressions)


def warm_search():
    """Load the keyword workbook and Chinese tokenizer before the first typed query.

    Both load lazily and take a noticeable moment, which otherwise lands on the
    first Chinese keystroke and makes search feel stuck.
    """
    try:
        _search_expression("脚步声")
    except Exception:
        logging.getLogger(__name__).warning("本地关键词预热未完成，首次查询时重试", exc_info=True)


def list_items(db, project_id, *, query="", folder=None, group=None, tag=None, ucs=None, filename_category=None,
               favorite=False, audio_format=None, channels=None, sample_rate=None,
               min_duration=None, max_duration=None, sort="newest", limit=100, cursor=None,
               offset=0, count=False, file_id=None):
    expressions = ["f.project_id=?"]
    params = [project_id]
    if file_id:
        expressions.append("f.file_uuid=?")
        params.append(file_id)
    match = _search_expression(query[:300]) if query.strip() else ""
    if query.strip() and not match:
        return {"files": [], "next_cursor": None, "total": 0}
    folder = canonicalize_path(folder) if folder else None
    if not filename_category:
        migrated = rust_worker.search(
            db, project_id, match, file_id, offset, q=query[:300], folder=folder, group=group or None,
            tag=tag or None, ucs=ucs, favorite=favorite, format=audio_format, channels=channels,
            sample_rate=sample_rate, min_duration=min_duration, max_duration=max_duration, sort=sort,
            limit=limit, cursor=json.dumps(cursor) if cursor else None, include_total=count,
        )
        if migrated is not None:
            return migrated
    join = "JOIN library_search ON library_search.rowid=f.id" if match else ""
    if match:
        expressions.append("library_search MATCH ?")
        params.append(match)
    if folder:
        expressions.append("f.canonical_path>=? AND f.canonical_path<?")
        params.extend(path_bounds(folder))
    if group:
        expressions.append("EXISTS (SELECT 1 FROM library_group_files g WHERE g.file_id=f.id AND g.folder_id=?)")
        params.append(group)
    if tag:
        expressions.append("EXISTS (SELECT 1 FROM json_each(f.tags) WHERE value=?)")
        params.append(tag)
    if filename_category:
        expressions.append("soundbot_filename_category(f.filename)=?")
        params.append(filename_category)
    if favorite:
        expressions.append("f.favorite=1")
    for field, operator, value in (
        ("ucs", "=", ucs), ("format", "=", audio_format), ("channels", "=", channels),
        ("sample_rate", "=", sample_rate), ("duration", ">=", min_duration),
        ("duration", "<=", max_duration),
    ):
        if value is not None:
            expressions.append(f"f.{field}{operator}?")
            params.append(value)
    score = "bm25(library_search, 10, 3, 6, 8, 9, 3, 1)" if match else "0.0"
    field, direction = ("rank", "ASC") if match else _SORTS.get(sort, _SORTS["newest"])
    where = " AND ".join(expressions)
    with db.get_cursor() as cur:
        total = cur.execute(
            f"SELECT COUNT(*) FROM files f {join} WHERE {where}", params
        ).fetchone()[0] if count else None
        select = f"""SELECT f.id AS row_id, f.file_uuid AS id, f.filename, f.path, f.format,
            COALESCE(f.user_title,f.title) AS title, COALESCE(f.user_description,f.description) AS description,
            f.keywords, f.library_name, f.ucs, f.sample_rate, f.channels,
            f.duration, f.file_size AS size, f.tags, f.favorite, f.missing, f.probe_error,
            f.created_at, f.source_fingerprint, f.waveform_fingerprint,
            soundbot_parent(f.canonical_path) AS folder_key, {score} AS rank
            FROM files f {join} WHERE {where}"""
        if cursor:
            compare = ">" if direction == "ASC" else "<"
            value, row_id = cursor
            if match:
                # SQLite FTS5 restricts bm25() to the MATCH query context.
                select = f"SELECT * FROM ({select}) AS page WHERE (rank, row_id) > (?, ?)"
                params.extend((value, row_id))
                field = "rank"
            else:
                select += f" AND ({field}, f.id) {compare} (?, ?)"
                params.extend((value, row_id))
        order = f"{field} {direction}, row_id {direction}"
        rows = cur.execute(f"{select} ORDER BY {order} LIMIT ? OFFSET ?",
                           (*params, limit + 1, offset)).fetchall()
    items = []
    for row in rows[:limit]:
        item = dict(row)
        item["tags"] = json.loads(item["tags"] or "[]")
        item["format"] = item["format"] or Path(item["path"]).suffix[1:].lower()
        item["favorite"] = bool(item["favorite"])
        item["missing"] = bool(item["missing"])
        items.append(item)
    next_cursor = None
    if len(rows) > limit:
        last = rows[limit - 1]
        column = "rank" if match else {"name": "filename", "duration": "duration", "folder": "folder_key"}.get(
            sort.removesuffix("_desc"), "row_id")
        next_cursor = [last[column], last["row_id"]]
    return {"files": items, "next_cursor": next_cursor, "total": total}


class Candidate(NamedTuple):
    path: str
    key: str
    size: int
    mtime: int
    native: object = _UNPROBED


def _candidate(path, stat):
    return Candidate(str(path), canonicalize_path(str(path)), stat.st_size, stat.st_mtime_ns)


def _with_native_probes(items):
    items = list(items)
    wav_positions = [index for index, item in enumerate(items) if Path(item.path).suffix.lower() == ".wav"]
    if wav_positions:
        results = rust_worker.probe_batch([items[index].path for index in wav_positions])
        if results is not None:
            for index, metadata in zip(wav_positions, results, strict=True):
                items[index] = items[index]._replace(native=metadata)
    return items


def _probe(item):
    from core.audio_service import AudioMetadata, AudioServiceError, get_audio_service
    from core.ucs_keywords import category_codes

    try:
        service = get_audio_service()
        if item.native is _UNPROBED:
            info = service.probe(item.path)
        elif item.native is None:
            info = service.probe(item.path, rust=False)
        else:
            info = AudioMetadata(**item.native)
        tags = {str(key).lower(): str(value)[:4096] for key, value in info.tags.items()}
        ucs = tags.get("catid") or tags.get("cat_id") or tags.get("ucs") or ""
        if not ucs:
            prefix = Path(item.path).stem.split("_", 1)[0]
            ucs = category_codes().get(prefix.casefold(), "")
        return item, (
            info.duration, info.sample_rate, info.channels, info.format,
            tags.get("title", ""), tags.get("description") or tags.get("comment", ""),
            tags.get("keywords") or tags.get("keyword", ""), tags.get("library") or tags.get("library_name", ""), ucs, None,
        )
    except (OSError, AudioServiceError) as exc:
        reason = exc.details.get("reason") if isinstance(exc, AudioServiceError) else None
        error = f"{exc} · {reason}" if reason else str(exc)
        return item, (0, 0, 0, Path(item.path).suffix[1:].lower(), "", "", "", "", "", error)


def create_import(db, project_id, *, root=None, paths=(), recursive=True, source_id=None):
    job_id = uuid4().hex
    with _WRITE_LOCK, db.get_cursor() as cur:
        if root:
            key = canonicalize_path(root)
            cur.execute("DELETE FROM library_excluded_folders WHERE project_id=? AND canonical_path=?",
                        (project_id, key))
            cur.execute(
                """INSERT INTO library_sources(id, project_id, path, canonical_path, recursive)
                VALUES (?, ?, ?, ?, ?) ON CONFLICT(project_id, canonical_path)
                DO UPDATE SET path=excluded.path, recursive=excluded.recursive""",
                (uuid4().hex, project_id, root, key, int(recursive)),
            )
            source_id = cur.execute(
                "SELECT id FROM library_sources WHERE project_id=? AND canonical_path=?", (project_id, key)
            ).fetchone()[0]
        if source_id:
            source = cur.execute("SELECT path FROM library_sources WHERE project_id=? AND id=?",
                                 (project_id, source_id)).fetchone()
            if not source:
                raise ValueError("来源目录不存在")
            root = source["path"]
        cur.execute("INSERT INTO jobs(id,project_id,kind,stage) VALUES (?,?,'catalog_import','queued')",
                    (job_id, project_id))
        cur.execute("INSERT INTO catalog_imports(job_id,source_id,files_json) VALUES (?,?,?)",
                    (job_id, source_id, json.dumps(list(paths))))
        if root:
            cur.execute("INSERT INTO import_directories(job_id,path) VALUES (?,?)", (job_id, root))
    return job_id


def import_status(db, job_id):
    job = db.get_job(job_id)
    if job:
        with db.get_cursor() as cur:
            details = cur.execute("SELECT * FROM catalog_imports WHERE job_id=?", (job_id,)).fetchone()
            if details:
                job.update({key: details[key] for key in ("discovered", "imported", "unchanged", "failures")})
                job["source_id"] = details["source_id"]
            if details or job['kind'] == 'metadata_refresh':
                job["failed_items"] = [dict(row) for row in cur.execute(
                    "SELECT path, message FROM import_failures WHERE job_id=? ORDER BY path LIMIT 100", (job_id,)
                )]
    return job


def retry_import(db, job_id, project_id):
    with db.get_cursor() as cur:
        task = cur.execute("SELECT source_id FROM catalog_imports WHERE job_id=?", (job_id,)).fetchone()
        paths = [row[0] for row in cur.execute("SELECT path FROM import_failures WHERE job_id=?", (job_id,))]
    if not task or not paths:
        raise ValueError("任务没有可重试的项目")
    return create_import(db, project_id, source_id=task["source_id"], paths=() if task["source_id"] else paths)


def _write_failure(cur, job_id, path, message):
    cur.execute("""INSERT INTO import_failures(job_id,path,message) VALUES (?,?,?)
        ON CONFLICT(job_id,path) DO UPDATE SET message=excluded.message""",
        (job_id, path, message))


def _commit_batch(db, job_id, project_id, source_id, items, pool, explicit, path_failures=(), *,
                  source_root=None, timings=None):
    from core.audio_service import FileFingerprint

    started = perf_counter()
    keys = [item.key for item in items]
    slots = ",".join("?" for _ in keys)
    with db.get_cursor() as cur:
        known = {row["canonical_path"]: row for row in cur.execute(
            f"""SELECT f.id,f.canonical_path,f.mtime_ns,f.file_size,f.probe_error,s.scan_id
            FROM files f LEFT JOIN source_files s ON s.file_id=f.id AND s.source_id=?
            WHERE f.project_id=? AND f.canonical_path IN ({slots})""", (source_id, project_id, *keys))}
        excluded = set() if explicit else {row[0] for row in cur.execute(
            f"SELECT canonical_path FROM library_exclusions WHERE project_id=? AND canonical_path IN ({slots})",
            (project_id, *keys))}
        excluded_folders = _excluded_folder_prefixes(cur, project_id, source_root) if source_root else ()
    unchanged = {}
    pending = {}
    discovered = len(path_failures)
    for item in {item.key: item for item in items}.values():
        if item.key in excluded or item.key.startswith(excluded_folders):
            continue
        prior = known.get(item.key)
        if prior and prior["scan_id"] == job_id:
            continue
        discovered += 1
        if prior and prior["mtime_ns"] == item.mtime and prior["file_size"] == item.size and not prior["probe_error"]:
            unchanged[item.key] = prior["id"]
        else:
            pending[item.key] = item
    probe_started = perf_counter()
    results = list(pool.map(_probe, _with_native_probes(pending.values())))
    commit_started = perf_counter()
    with _WRITE_LOCK, db.get_cursor() as cur:
        if not cur.execute(
            "SELECT 1 FROM jobs WHERE id=? AND state='running' AND cancel_requested=0", (job_id,)
        ).fetchone():
            return
        excluded_folders = _excluded_folder_prefixes(cur, project_id, source_root) if source_root else ()
        unchanged = {key: file_id for key, file_id in unchanged.items() if not key.startswith(excluded_folders)}
        for path, message in path_failures:
            _write_failure(cur, job_id, path, message)
        if path_failures and source_id:
            cur.execute("UPDATE catalog_imports SET incomplete=1 WHERE job_id=?", (job_id,))
        failures = len(path_failures)
        unchanged_count = len(unchanged)
        inserted = 0
        if unchanged:
            ids = tuple(unchanged.values())
            still_present = {row[0] for row in cur.execute(
                f"SELECT id FROM files WHERE id IN ({','.join('?' for _ in ids)})", ids,
            )}
            # A different source can be removed between the lookup and this write.
            for item in {item.key: item for item in items}.values():
                if item.key not in unchanged or unchanged[item.key] in still_present:
                    continue
                del unchanged[item.key]
                unchanged_count -= 1
                results.append(_probe(item))
        for item, fields in results:
            # A user may have excluded the record while the probe ran.
            if item.key.startswith(excluded_folders):
                continue
            if not explicit and cur.execute(
                "SELECT 1 FROM library_exclusions WHERE project_id=? AND canonical_path=?",
                (project_id, item.key),
            ).fetchone():
                continue
            fingerprint = FileFingerprint(item.size, item.mtime).source_key
            file_id = cur.execute("""
                INSERT INTO files(file_uuid,project_id,path,canonical_path,filename,file_size,mtime_ns,
                    source_fingerprint,duration,sample_rate,channels,format,title,description,keywords,library_name,ucs,
                    probe_error,imported_individually)
                VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
                ON CONFLICT(project_id,canonical_path) DO UPDATE SET
                    path=excluded.path, filename=excluded.filename, file_size=excluded.file_size,
                    mtime_ns=excluded.mtime_ns, source_fingerprint=excluded.source_fingerprint,
                    duration=excluded.duration, sample_rate=excluded.sample_rate, channels=excluded.channels,
                    format=excluded.format, title=excluded.title, description=excluded.description,
                    keywords=excluded.keywords, library_name=excluded.library_name, ucs=excluded.ucs,
                    probe_error=excluded.probe_error, missing=0, updated_at=CURRENT_TIMESTAMP,
                    peaks_json=CASE WHEN files.source_fingerprint=excluded.source_fingerprint THEN files.peaks_json END,
                    waveform_fingerprint=CASE WHEN files.source_fingerprint=excluded.source_fingerprint
                        THEN files.waveform_fingerprint END
                RETURNING id,file_uuid
                """, (uuid4().hex, project_id, item.path, item.key,
                      Path(item.path).name, item.size, item.mtime, fingerprint, *fields, int(explicit))).fetchone()
            if item.key in known:
                cur.execute("""UPDATE file_artifacts SET state='stale',source_fingerprint=?
                    WHERE file_uuid=? AND source_fingerprint IS NOT ?""",
                    (fingerprint, file_id["file_uuid"], fingerprint))
            unchanged[item.key] = file_id["id"]
            inserted += 1
            if fields[-1]:
                failures += 1
                _write_failure(cur, job_id, item.path, fields[-1])
            else:
                cur.execute("DELETE FROM import_failures WHERE job_id=? AND path=?", (job_id, item.path))
        for key, file_id in unchanged.items():
            if explicit:
                cur.execute("DELETE FROM library_exclusions WHERE project_id=? AND canonical_path=?", (project_id, key))
                cur.execute("UPDATE files SET imported_individually=1 WHERE id=? AND imported_individually=0", (file_id,))
            if source_id:
                cur.execute("""INSERT INTO source_files(source_id,file_id,scan_id)
                    SELECT ?,id,? FROM files WHERE id=? ON CONFLICT(source_id,file_id)
                    DO UPDATE SET scan_id=excluded.scan_id""", (source_id, job_id, file_id))
            cur.execute("UPDATE files SET missing=0 WHERE id=? AND missing=1", (file_id,))
        processed = len(items) + len(path_failures) if explicit else discovered
        cur.execute("""UPDATE catalog_imports SET discovered=discovered+?,imported=imported+?,
            unchanged=unchanged+?,failures=failures+? WHERE job_id=?""",
            (processed, inserted, unchanged_count, failures, job_id))
        cur.execute("""UPDATE jobs SET total=total+?,processed=processed+?,updated_at=CURRENT_TIMESTAMP
            WHERE id=?""", (processed, processed, job_id))
    if timings is not None:
        timings["lookup"] += probe_started - started
        timings["probe"] += commit_started - probe_started
        timings["write"] += perf_counter() - commit_started


def _scan_directory(db, job_id, project_id, source, directory, pool, timings=None):
    import config

    root = source["canonical_path"]
    directory_prefix, _ = path_bounds(canonicalize_path(directory))
    with db.get_cursor() as cur:
        if directory_prefix.startswith(_excluded_folder_prefixes(cur, project_id, root)):
            return True

    def flush():
        if _stopping(db, job_id):
            return False
        if batch or failures:
            _commit_batch(db, job_id, project_id, source["id"], batch, pool, False, failures,
                          source_root=root, timings=timings)
            batch.clear()
            failures.clear()
        if directories:
            with _WRITE_LOCK, db.get_cursor() as cur:
                cur.executemany("""INSERT OR IGNORE INTO import_directories(job_id,path)
                    SELECT id,? FROM jobs WHERE id=? AND state='running'""", ((path, job_id) for path in directories))
            directories.clear()
        return not _stopping(db, job_id)

    batch, directories, failures = [], [], []
    with rust_worker.scan_directory(directory, bool(source["recursive"])) as native:
        if native is not None:
            for entries in native:
                if _stopping(db, job_id):
                    return False
                for entry in entries:
                    path = entry["path"]
                    match entry["kind"]:
                        case "directory":
                            directories.append(path)
                        case "file":
                            batch.append(Candidate(path, canonicalize_path(path), entry["size"], entry["modified_ns"]))
                        case "failure":
                            failures.append((path, entry["message"]))
                        case _:
                            raise OSError("无法识别 Rust 导入扫描条目")
                    if (len(batch) + len(failures) >= BATCH_SIZE or len(directories) >= BATCH_SIZE) and not flush():
                        return False
            return flush()

    with os.scandir(directory) as entries:
        for index, entry in enumerate(entries):
            if index % BATCH_SIZE == 0 and _stopping(db, job_id):
                return False
            if entry.name.startswith("._"):
                continue
            try:
                if entry.is_dir(follow_symlinks=False):
                    if source["recursive"]:
                        directories.append(entry.path)
                elif Path(entry.name).suffix.lower() in config.AUDIO_FORMAT_CAPABILITIES and entry.is_file():
                    batch.append(_candidate(entry.path, entry.stat()))
            except OSError as exc:
                failures.append((entry.path, str(exc)))
            if (len(batch) + len(failures) >= BATCH_SIZE or len(directories) >= BATCH_SIZE) and not flush():
                return False
        return flush()


def _stopping(db, job_id):
    job = db.get_job(job_id)
    return not job or job["cancel_requested"] or job["state"] != "running"


def run_import(db, job_id, *, timings=None):
    with _WRITE_LOCK, db.get_cursor() as cur:
        claimed = cur.execute("""UPDATE jobs SET state='running',stage='importing',cancel_requested=0
            WHERE id=? AND state='pending' AND cancel_requested=0 RETURNING project_id""", (job_id,)).fetchone()
        if not claimed:
            return
        task = cur.execute("SELECT * FROM catalog_imports WHERE job_id=?", (job_id,)).fetchone()
        source = cur.execute("SELECT * FROM library_sources WHERE id=?", (task["source_id"],)).fetchone()
    project_id = claimed["project_id"]
    try:
        from core.ucs_keywords import category_codes

        category_codes()
        with ThreadPoolExecutor(max_workers=4, thread_name_prefix="soundbot-probe") as pool:
            if source:
                while not _stopping(db, job_id):
                    with db.get_cursor() as cur:
                        directory = cur.execute("""SELECT id,path FROM import_directories
                            WHERE job_id=? ORDER BY id LIMIT 1""", (job_id,)).fetchone()
                    if directory is None:
                        break
                    try:
                        if not _scan_directory(db, job_id, project_id, source, directory["path"], pool, timings):
                            break
                    except OSError as exc:
                        with _WRITE_LOCK, db.get_cursor() as cur:
                            if not cur.execute("SELECT 1 FROM jobs WHERE id=?", (job_id,)).fetchone():
                                return
                            _write_failure(cur, job_id, directory["path"], str(exc))
                            cur.execute("""UPDATE catalog_imports SET failures=failures+1,incomplete=1
                                WHERE job_id=?""", (job_id,))
                    with _WRITE_LOCK, db.get_cursor() as cur:
                        cur.execute("DELETE FROM import_directories WHERE id=?", (directory["id"],))
            else:
                paths = iter(json.loads(task["files_json"])[task["discovered"]:])
                while not _stopping(db, job_id) and (chunk := list(islice(paths, BATCH_SIZE))):
                    items, failed = [], []
                    for path in chunk:
                        try:
                            stat = os.stat(path)
                            if not Path(path).is_file():
                                raise ValueError("路径不是音频文件")
                            items.append(_candidate(path, stat))
                        except (OSError, ValueError) as exc:
                            failed.append((path, str(exc)))
                    _commit_batch(db, job_id, project_id, None, items, pool, True, failed, timings=timings)
        with _WRITE_LOCK, db.get_cursor() as cur:
            job = cur.execute("SELECT * FROM jobs WHERE id=?", (job_id,)).fetchone()
            if not job:
                return
            if job["cancel_requested"] or job["state"] != "running":
                cur.execute("UPDATE jobs SET state='cancelled', stage='paused' WHERE id=?", (job_id,))
                return
            progress = cur.execute("SELECT incomplete,failures FROM catalog_imports WHERE job_id=?", (job_id,)).fetchone()
            incomplete = progress["incomplete"]
            if source and not incomplete:
                cur.execute("""UPDATE files SET missing=1 WHERE id IN (
                    SELECT file_id FROM source_files WHERE source_id=? AND scan_id<>?
                    ) AND canonical_path>=? AND canonical_path<?
                    AND (? OR instr(substr(canonical_path,?),'/')=0)""",
                    (source["id"], job_id, *path_bounds(source["canonical_path"]),
                     source["recursive"], len(path_bounds(source["canonical_path"])[0]) + 1))
            cur.execute("UPDATE jobs SET state='completed',stage=? WHERE id=?",
                        ("partial" if incomplete or progress["failures"] else "done", job_id))
    except Exception as exc:
        db.update_job(job_id, state="failed", stage="interrupted", error_message=str(exc),
                      error_code="catalog_import_failed")


def sources(db, project_id):
    native = rust_worker.catalog_view(db, project_id, "sources")
    if native is not None:
        return native
    with db.get_cursor() as cur:
        return [dict(row) for row in cur.execute("""SELECT s.id,s.path,s.canonical_path,s.recursive,COUNT(f.file_id) AS count
            FROM library_sources s LEFT JOIN source_files f ON f.source_id=s.id
            WHERE s.project_id=? GROUP BY s.id ORDER BY s.path COLLATE NOCASE""", (project_id,))]


def _delete_source_registrations(cur, project_id, path_predicate, paths):
    scoped = f"project_id=? AND {path_predicate}"
    cur.execute(f"""DELETE FROM jobs WHERE id IN (SELECT job_id FROM catalog_imports WHERE source_id IN (
        SELECT id FROM library_sources WHERE {scoped}))""", (project_id, *paths))
    mappings = cur.execute("SELECT id,folder_path FROM imported_folder_mappings WHERE project_id=?",
                           (project_id,)).fetchall()
    matching = {row[0] for row in cur.execute(
        f"SELECT canonical_path FROM library_sources WHERE {scoped}", (project_id, *paths))}
    if matching:
        cur.executemany("DELETE FROM imported_folder_mappings WHERE id=?", (
            (row['id'],) for row in mappings if canonicalize_path(row['folder_path']) in matching))
    cur.execute(f"DELETE FROM library_sources WHERE {scoped}", (project_id, *paths))


def remove_source(db, project_id, source_id):
    with _WRITE_LOCK, db.get_cursor() as cur:
        cur.execute("BEGIN IMMEDIATE")
        source = cur.execute("SELECT 1 FROM library_sources WHERE id=? AND project_id=?",
                             (source_id, project_id)).fetchone()
        if not source:
            return None
        removed = cur.execute("""DELETE FROM files WHERE project_id=? AND imported_individually=0 AND id IN (
            SELECT file_id FROM source_files WHERE source_id=?
        ) AND NOT EXISTS (SELECT 1 FROM source_files WHERE file_id=files.id AND source_id<>?)""",
            (project_id, source_id, source_id)).rowcount
        _delete_source_registrations(cur, project_id, "id=?", (source_id,))
    return removed


def _remove_folder_items(cur, project_id, key):
    lo, hi = path_bounds(key)
    cur.execute("INSERT OR IGNORE INTO library_excluded_folders(project_id,canonical_path) VALUES (?,?)",
                (project_id, key))
    removed = cur.execute("DELETE FROM files WHERE project_id=? AND canonical_path>=? AND canonical_path<?",
                          (project_id, lo, hi)).rowcount
    _delete_source_registrations(cur, project_id,
                                 "(canonical_path=? OR (canonical_path>=? AND canonical_path<?))", (key, lo, hi))
    return removed


def remove_folder_items(db, project_id, folder):
    with _WRITE_LOCK, db.get_cursor() as cur:
        cur.execute("BEGIN IMMEDIATE")
        return _remove_folder_items(cur, project_id, canonicalize_path(folder))


def _folder_is_shared(cur, project_id, key):
    lo, hi = path_bounds(key)
    covering = 0
    for root, recursive in cur.execute("SELECT canonical_path,recursive FROM library_sources WHERE project_id=?",
                                       (project_id,)):
        if root != key and lo <= root < hi:
            return True
        if root == key or (recursive and key.startswith(path_bounds(root)[0])):
            covering += 1
            if covering > 1:
                return True
    return cur.execute("""SELECT 1 FROM files f WHERE f.project_id=? AND f.canonical_path>=? AND f.canonical_path<?
        AND EXISTS(SELECT 1 FROM source_files WHERE file_id=f.id LIMIT 1 OFFSET 1) LIMIT 1""",
                       (project_id, lo, hi)).fetchone() is not None


def dismiss_folder(db, project_id, folder, *, remove_import=False):
    """Plan and, if requested, remove a folder only when no other source covers it."""
    key = canonicalize_path(folder)
    if not remove_import:
        with db.get_cursor() as cur:
            return {"shared": _folder_is_shared(cur, project_id, key), "removed": 0}
    with _WRITE_LOCK, db.get_cursor() as cur:
        cur.execute("BEGIN IMMEDIATE")
        shared = _folder_is_shared(cur, project_id, key)
        return {"shared": shared, "removed": 0 if shared else _remove_folder_items(cur, project_id, key)}


def facets(db, project_id):
    with db.get_cursor() as cur:
        tags = [dict(row) for row in cur.execute("""WITH tags AS (
                SELECT t.value AS name,COUNT(*) AS count
                FROM files f,json_each(f.tags) t WHERE f.project_id=? GROUP BY t.value
            ), placed AS (
                SELECT tags.name,tags.count,a.folder_id FROM tags
                LEFT JOIN library_tag_folder_tags a ON a.project_id=? AND a.tag=tags.name
            )
            SELECT * FROM (SELECT * FROM placed WHERE folder_id IS NULL ORDER BY count DESC,name LIMIT 1000)
            UNION ALL SELECT * FROM placed WHERE folder_id IS NOT NULL""", (project_id, project_id))]
        tag_folders = [dict(row) for row in cur.execute(
            "SELECT id,name FROM library_tag_folders WHERE project_id=? ORDER BY name_key", (project_id,)
        )]
        ucs = [dict(row) for row in cur.execute("""SELECT ucs AS name,COUNT(*) AS count
            FROM files WHERE project_id=? AND ucs<>'' GROUP BY ucs ORDER BY ucs""", (project_id,))]
        filename_categories = [dict(row) for row in cur.execute("""SELECT soundbot_filename_category(filename) AS name,
            COUNT(*) AS count FROM files WHERE project_id=? AND soundbot_filename_category(filename)>''
            GROUP BY soundbot_filename_category(filename) ORDER BY name""", (project_id,))]
    return {"tags": tags, "tag_folders": tag_folders, "ucs": ucs, "filename_categories": filename_categories,
            "groups": db.get_user_folders(project_id)}


def create_tag_folder(db, project_id, name):
    name = unicodedata.normalize("NFC", name.strip())
    if not name or len(name) > 100 or any(unicodedata.category(char) == "Cc" for char in name):
        raise ValueError("请输入 1 至 100 个字符的标签夹名称")
    folder_id = uuid4().hex
    with _WRITE_LOCK, db.get_cursor() as cur:
        created = cur.execute("""INSERT INTO library_tag_folders(project_id,id,name,name_key)
            SELECT id,?,?,? FROM projects WHERE id=?
            ON CONFLICT(project_id,name_key) DO NOTHING""", (folder_id, name, name.casefold(), project_id))
        return {"id": folder_id, "name": name} if created.rowcount else None


def delete_tag_folder(db, project_id, folder_id):
    with _WRITE_LOCK, db.get_cursor() as cur:
        return bool(cur.execute("DELETE FROM library_tag_folders WHERE project_id=? AND id=?",
                                (project_id, folder_id)).rowcount)


def place_tag(db, project_id, tag, folder_id):
    with _WRITE_LOCK, db.get_cursor() as cur:
        if folder_id is None:
            cur.execute("DELETE FROM library_tag_folder_tags WHERE project_id=? AND tag=?", (project_id, tag))
            return True
        return bool(cur.execute("""INSERT INTO library_tag_folder_tags(project_id,tag,folder_id)
            SELECT project_id,?,id FROM library_tag_folders WHERE project_id=? AND id=?
            ON CONFLICT(project_id,tag) DO UPDATE SET folder_id=excluded.folder_id
            """, (tag, project_id, folder_id)).rowcount)


def asset_groups(db, project_id, file_id):
    native = rust_worker.catalog_view(db, project_id, "groups", file_id=file_id)
    if native is not None:
        return native
    with db.get_cursor() as cur:
        return [dict(row) for row in cur.execute("""
            SELECT uf.id, uf.name, EXISTS (
                SELECT 1 FROM library_group_files gf JOIN files f ON f.id=gf.file_id
                WHERE gf.folder_id=uf.id AND f.project_id=uf.project_id AND f.file_uuid=?
            ) AS member
            FROM user_folders uf WHERE uf.project_id=?
            ORDER BY uf.sort_order, uf.created_at
            """, (file_id, project_id))]


def folders(db, project_id, folder=None):
    key = canonicalize_path(folder) if folder is not None else None
    native = rust_worker.catalog_view(db, project_id, "folders", folder=key)
    if native is not None:
        return native
    with db.get_cursor() as cur:
        if folder is None:
            roots = sources(db, project_id)
            registered = {canonicalize_path(root["path"]).rstrip("/"): root["recursive"] for root in roots}
            loose = cur.execute("""SELECT soundbot_parent(canonical_path) AS path, COUNT(*) AS count
                FROM files f WHERE project_id=? AND NOT EXISTS (
                    SELECT 1 FROM source_files sf WHERE sf.file_id=f.id)
                GROUP BY soundbot_parent(canonical_path) ORDER BY 1""", (project_id,))
            for row in loose:
                path = row["path"]
                if re.fullmatch(r"[a-z]:", path):
                    path += "/"
                # Individually imported assets already appear beneath a recursive source covering their path.
                key = path.rstrip("/")
                ancestors = key.split("/")
                covered = any(registered.get("/".join(ancestors[:end]))
                              for end in range(1, len(ancestors)))
                if key not in registered and not covered:
                    roots.append({"path": path, "count": row["count"]})
            return roots
        lo, hi = path_bounds(key)
        return [dict(row) for row in cur.execute("""
            WITH paths AS (
                SELECT SUBSTR(canonical_path, ?) AS relative FROM files
                WHERE project_id=? AND canonical_path>=? AND canonical_path<?
            )
            SELECT ? || SUBSTR(relative,1,INSTR(relative,'/')-1) AS path, COUNT(*) AS count
            FROM paths WHERE INSTR(relative,'/')>0 GROUP BY path ORDER BY path COLLATE NOCASE
            """, (len(lo) + 1, project_id, lo, hi, lo))]


def mutate_items(db, project_id, ids, action, value):
    if not ids:
        return 0
    slots = ",".join("?" for _ in ids)
    with _WRITE_LOCK, db.get_cursor() as cur:
        params = (project_id, *ids)
        where = f"project_id=? AND file_uuid IN ({slots})"
        if action == "remove":
            cur.execute(f"""INSERT OR IGNORE INTO library_exclusions(project_id,canonical_path)
                SELECT project_id,canonical_path FROM files WHERE {where}""", params)
            cur.execute(f"DELETE FROM files WHERE {where}", params)
        elif action == "favorite":
            cur.execute(f"UPDATE files SET favorite=? WHERE {where}", (int(bool(value)), *params))
        elif action in ("group", "ungroup"):
            if not isinstance(value, str) or not cur.execute(
                "SELECT 1 FROM user_folders WHERE id=? AND project_id=?", (value, project_id)
            ).fetchone():
                raise ValueError("分组不存在")
            if action == "group":
                cur.execute(f"""INSERT OR IGNORE INTO library_group_files(folder_id,file_id)
                    SELECT ?,id FROM files WHERE {where}""", (value, *params))
            else:
                cur.execute(f"""DELETE FROM library_group_files WHERE folder_id=?
                    AND file_id IN (SELECT id FROM files WHERE {where})""", (value, *params))
        elif action == "tags":
            rows = cur.execute(f"SELECT id,tags FROM files WHERE {where}", params).fetchall()
            cur.executemany("UPDATE files SET tags=? WHERE id=?", (
                (json.dumps(list(dict.fromkeys([*json.loads(row["tags"] or "[]"), *value])),
                            ensure_ascii=False), row["id"]) for row in rows
            ))
        elif action == "metadata":
            tags = value.get("tags")
            tag_json = json.dumps(list(dict.fromkeys(tags)), ensure_ascii=False) if tags is not None else None
            cur.execute(f"UPDATE files SET user_title=?,user_description=?,tags=COALESCE(?,tags) WHERE {where}",
                        (value["title"], value["description"], tag_json, *params))
        else:
            raise ValueError("未知操作")
        return cur.rowcount


def relocate(db, project_id, destination, *, file_id=None, source_id=None):
    from core.audio_service import FileFingerprint

    if file_id:
        target = Path(destination).resolve(strict=True)
        if not target.is_file():
            raise ValueError("目标文件不可用")
        candidate = _candidate(target, target.stat())
        item, metadata = _probe(candidate)
        if metadata[-1]:
            raise ValueError(metadata[-1])
        fingerprint = FileFingerprint(item.size, item.mtime).source_key
        with _WRITE_LOCK, db.get_cursor() as cur:
            row = cur.execute("SELECT id,canonical_path FROM files WHERE file_uuid=? AND project_id=?",
                              (file_id, project_id)).fetchone()
            if not row:
                raise ValueError("素材不存在")
            cur.execute("""UPDATE files SET path=?,canonical_path=?,filename=?,missing=0,
                mtime_ns=?,file_size=?,source_fingerprint=?,
                duration=?,sample_rate=?,channels=?,format=?,title=?,description=?,keywords=?,
                library_name=?,ucs=?,probe_error=?,
                peaks_json=CASE WHEN source_fingerprint IS ? THEN peaks_json END,
                waveform_fingerprint=CASE WHEN source_fingerprint IS ? THEN waveform_fingerprint END
                WHERE id=?""", (item.path, item.key, target.name, item.mtime, item.size, fingerprint,
                                *metadata, fingerprint, fingerprint, row["id"]))
            cur.execute("""UPDATE file_artifacts SET state='stale',source_fingerprint=?
                WHERE file_uuid=? AND source_fingerprint IS NOT ?""", (fingerprint, file_id, fingerprint))
            if row["canonical_path"] != item.key:
                cur.execute("""DELETE FROM source_files WHERE file_id=? AND source_id IN (
                    SELECT id FROM library_sources WHERE substr(?,1,length(rtrim(canonical_path,'/'))+1) <> rtrim(canonical_path,'/') || '/')""",
                    (row["id"], item.key))
            return 1

    target = Path(destination).resolve(strict=True)
    if not target.is_dir():
        raise ValueError("目标目录不可用")
    with _WRITE_LOCK, db.get_cursor() as cur:
        source = cur.execute("SELECT * FROM library_sources WHERE id=? AND project_id=?",
                             (source_id, project_id)).fetchone()
        if not source:
            raise ValueError("来源目录不可用")
        old = source["canonical_path"]
        new = canonicalize_path(str(target))
        if old == new:
            return 0
        if canonical_path_is_within(new, old) or canonical_path_is_within(old, new):
            raise ValueError("请选择与原目录不重叠的新位置")
        lo, hi = path_bounds(old)
        prefix = new.rstrip("/") + "/"
        changed = cur.execute("""UPDATE files SET
            path=? || SUBSTR(canonical_path,?),canonical_path=? || SUBSTR(canonical_path,?)
            WHERE project_id=? AND canonical_path>=? AND canonical_path<?""",
            (prefix, len(lo)+1, prefix, len(lo)+1, project_id, lo, hi)).rowcount
        cur.execute("""UPDATE library_exclusions SET canonical_path=? || SUBSTR(canonical_path,?)
            WHERE project_id=? AND canonical_path>=? AND canonical_path<?""",
            (prefix, len(lo)+1, project_id, lo, hi))
        cur.execute("""INSERT OR IGNORE INTO library_excluded_folders(project_id,canonical_path)
            SELECT project_id, ? || SUBSTR(canonical_path,?) FROM library_excluded_folders
            WHERE project_id=? AND canonical_path>=? AND canonical_path<?""",
            (prefix, len(lo)+1, project_id, lo, hi))
        cur.execute("DELETE FROM library_excluded_folders WHERE project_id=? AND canonical_path>=? AND canonical_path<?",
                    (project_id, lo, hi))
        cur.execute("""UPDATE library_sources SET path=? || SUBSTR(canonical_path,?),
            canonical_path=? || SUBSTR(canonical_path,?)
            WHERE project_id=? AND canonical_path>=? AND canonical_path<?""",
            (prefix, len(lo)+1, prefix, len(lo)+1, project_id, lo, hi))
        cur.execute("UPDATE library_sources SET path=?,canonical_path=? WHERE id=?", (str(target), new, source_id))
        cur.execute("""UPDATE import_directories SET path=? || SUBSTR(path,?)
            WHERE (path=? OR substr(path,1,?)=?) AND job_id IN (
              SELECT t.job_id FROM catalog_imports t JOIN jobs j ON j.id=t.job_id
              WHERE t.source_id IS NOT NULL AND j.project_id=? AND j.state<>'completed'
            )""", (str(target), len(source["path"])+1, source["path"],
                   len(source["path"].rstrip("/")+"/"), source["path"].rstrip("/")+"/", project_id))
        return changed


def list_jobs(db, project_id):
    with db.get_cursor() as cur:
        ids = [row[0] for row in cur.execute(
            "SELECT id FROM jobs WHERE project_id=? ORDER BY created_at DESC, rowid DESC LIMIT 30",
            (project_id,),
        )]
    return [import_status(db, job_id) for job_id in ids]


def active_jobs(db):
    with db.get_cursor() as cur:
        return [dict(row) for row in cur.execute("""
            SELECT j.id, j.project_id, j.kind, j.state, j.processed, p.name AS library_name,
                   i.discovered, i.imported, i.unchanged, i.failures,
                   CASE WHEN i.job_id IS NULL THEN j.total WHEN i.source_id IS NULL
                        THEN json_array_length(i.files_json) END AS expected
            FROM jobs j JOIN projects p ON p.id=j.project_id
            LEFT JOIN catalog_imports i ON i.job_id=j.id
            WHERE j.state IN ('pending', 'running')
            ORDER BY j.created_at, j.rowid
        """)]


def rebuild_job(db, job_id):
    try:
        with _WRITE_LOCK, db.get_cursor() as cur:
            job = cur.execute("UPDATE jobs SET state='running',stage='indexing' "
                              "WHERE id=? AND state='pending' RETURNING project_id", (job_id,)).fetchone()
        if job:
            with _WRITE_LOCK, db.get_cursor() as cur:
                rebuild_keywords(cur, job['project_id'])
                cur.execute("UPDATE jobs SET state='completed',stage='done' WHERE id=?", (job_id,))
    except sqlite3.Error as exc:
        db.update_job(job_id, state="failed", stage="indexing", error_message=str(exc))


def keyword_count(db, project_id):
    with db.get_cursor() as cur:
        return cur.execute("""SELECT COUNT(*) FROM files f JOIN library_search s ON s.rowid=f.id
            WHERE f.project_id=?""", (project_id,)).fetchone()[0]


def _inspect_existing_file(path):
    try:
        return _candidate(path, os.stat(path)), None
    except OSError as exc:
        return None, str(exc)


def refresh_metadata_job(db, job_id):
    from core.audio_service import FileFingerprint

    try:
        with _WRITE_LOCK, db.get_cursor() as cur:
            job = cur.execute("UPDATE jobs SET state='running',stage='probing' "
                              "WHERE id=? AND state='pending' RETURNING project_id", (job_id,)).fetchone()
            if not job:
                return
            project_id = job['project_id']
            total, high = cur.execute("SELECT COUNT(*),COALESCE(MAX(id),0) FROM files WHERE project_id=?",
                                      (project_id,)).fetchone()
            cur.execute("UPDATE jobs SET total=? WHERE id=?", (total, job_id))
        last = processed = failures = 0
        with ThreadPoolExecutor(max_workers=4, thread_name_prefix="soundbot-metadata") as pool:
            while not _stopping(db, job_id):
                with db.get_cursor() as cur:
                    rows = cur.execute("""SELECT id,file_uuid,path,canonical_path FROM files
                        WHERE project_id=? AND id>? AND id<=? ORDER BY id LIMIT ?""",
                                       (project_id, last, high, BATCH_SIZE)).fetchall()
                if not rows:
                    break
                last = rows[-1]['id']
                inspected = list(pool.map(_inspect_existing_file, (row['path'] for row in rows)))
                candidates = _with_native_probes(item for item, _ in inspected if item is not None)
                probes = pool.map(_probe, candidates)
                updates = [next(probes) if item is not None else (None, (error,)) for item, error in inspected]
                with _WRITE_LOCK, db.get_cursor() as cur:
                    job = cur.execute("SELECT state,cancel_requested FROM jobs WHERE id=?", (job_id,)).fetchone()
                    if not job or job['state'] != 'running' or job['cancel_requested']:
                        break
                    for row, (item, fields) in zip(rows, updates):
                        if fields[-1]:
                            failures += 1
                            _write_failure(cur, job_id, row['path'], fields[-1])
                            continue
                        if item.key != row['canonical_path']:
                            failures += 1
                            _write_failure(cur, job_id, row['path'], '源文件位置已改变，请重新定位')
                            continue
                        fingerprint = FileFingerprint(item.size, item.mtime).source_key
                        changed = cur.execute("""UPDATE files SET file_size=?,mtime_ns=?,source_fingerprint=?,
                            duration=?,sample_rate=?,channels=?,format=?,title=?,description=?,keywords=?,
                            library_name=?,ucs=?,probe_error=?,missing=0,updated_at=CURRENT_TIMESTAMP,
                            peaks_json=CASE WHEN source_fingerprint=? THEN peaks_json END,
                            waveform_fingerprint=CASE WHEN source_fingerprint=? THEN waveform_fingerprint END
                            WHERE id=? AND file_uuid=? AND path=?""",
                                              (item.size, item.mtime, fingerprint, *fields, fingerprint, fingerprint,
                                               row['id'], row['file_uuid'], row['path'])).rowcount
                        if changed:
                            cur.execute("""UPDATE file_artifacts SET state='stale',source_fingerprint=?
                                WHERE file_uuid=? AND source_fingerprint IS NOT ?""",
                                        (fingerprint, row['file_uuid'], fingerprint))
                    processed += len(rows)
                    cur.execute("UPDATE jobs SET processed=? WHERE id=?", (processed, job_id))
        if _stopping(db, job_id):
            db.update_job(job_id, state='cancelled', stage='paused')
        else:
            db.update_job(job_id, state='completed', stage='partial' if failures else 'done', total=processed)
    except (OSError, sqlite3.Error, ValueError) as exc:
        db.update_job(job_id, state='failed', stage='probing', error_message=str(exc))
