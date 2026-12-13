// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::{Builder, Uuid};

use super::{id, json_query, mutations::folder_key};
use crate::sqlite::{Connection, Parameter, Parameter::*};

const KINDS: [&str; 3] = ["waveform", "audio_vector", "text_vector"];

pub(super) fn physical_key(path: &str) -> Result<String> {
    if path.is_empty() {
        return Ok(String::new());
    }
    let bytes = path.as_bytes();
    let drive = bytes.get(1) == Some(&b':') && bytes[0].is_ascii_alphabetic();
    if !cfg!(windows) && (drive || path.starts_with(r"\\") || path.starts_with("//")) {
        let normalized = path.to_lowercase().replace('\\', "/");
        let mut components = Vec::new();
        let (prefix, rest) = if drive {
            (&normalized[..2], &normalized[2..])
        } else {
            ("//", normalized.trim_start_matches('/'))
        };
        let rooted = !drive || rest.starts_with('/');
        for part in rest
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
        {
            if part == ".." && components.len() > if drive { 0 } else { 2 } {
                components.pop();
            } else if part != ".." || !rooted {
                components.push(part);
            }
        }
        let separator = if rooted && drive { "/" } else { "" };
        return Ok(format!("{prefix}{separator}{}", components.join("/")));
    }
    let path = Path::new(path);
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else if let Ok(rest) = path.strip_prefix("~") {
        let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        std::env::var_os(key)
            .map(PathBuf::from)
            .unwrap_or(std::env::current_dir()?)
            .join(rest)
    } else {
        std::env::current_dir()?.join(path)
    };
    folder_key(&absolute)
}

fn uuid(project: &str, path: &str) -> String {
    let mut input = Uuid::NAMESPACE_URL.as_bytes().to_vec();
    input.extend(format!("soundbot:{project}:{path}").as_bytes());
    let digest = crate::legacy_sha1::digest(input);
    Builder::from_sha1_bytes(*digest.first_chunk().expect("SHA-1 provides 20 bytes"))
        .into_uuid()
        .to_string()
}

fn project_id(old: &str) -> String {
    let stem = old.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && (b'1'..=b'9').contains(&stem.as_bytes()[3]));
    if old.len() <= 128
        && old
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && old
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        && !old.ends_with('.')
        && !reserved
    {
        old.to_owned()
    } else {
        format!(
            "legacy_{:.16}",
            format!("{:x}", Sha256::digest(old.as_bytes()))
        )
    }
}

pub(super) fn rebuild(db: &Connection) -> Result<()> {
    ensure!(
        db.query(
            "SELECT name FROM pragma_table_info('files') WHERE name='path'",
            &[]
        )? == ["path"],
        "Legacy catalog is missing its source paths"
    );
    db.exec("ALTER TABLE files RENAME TO files_legacy_v2")?;
    let base = include_str!("../schema_v9.sql")
        .replace("CREATE TABLE ", "CREATE TABLE IF NOT EXISTS ")
        .replace("CREATE INDEX ", "CREATE INDEX IF NOT EXISTS ");
    db.exec(&base)?;
    db.exec("INSERT OR IGNORE INTO projects(id,name,description) VALUES ('default','默认工程','系统默认工程')")?;
    let projects = db.query("SELECT id FROM projects ORDER BY id", &[])?;
    for old in &projects {
        let new = project_id(old);
        if &new == old {
            continue;
        }
        db.query("INSERT OR IGNORE INTO projects(id,name,description,temp_dir,created_at,updated_at,settings_json)
            SELECT ?,name,description,temp_dir,created_at,updated_at,settings_json FROM projects WHERE id=?",
            &[Text(&new),Text(old)])?;
        for table in [
            "recent_projects",
            "user_folders",
            "imported_folder_mappings",
        ] {
            db.query(
                &format!("UPDATE OR IGNORE {table} SET project_id=? WHERE project_id=?"),
                &[Text(&new), Text(old)],
            )?;
        }
        db.query("DELETE FROM projects WHERE id=?", &[Text(old)])?;
    }

    let columns: HashSet<String> = db
        .query("SELECT name FROM pragma_table_info('files_legacy_v2')", &[])?
        .into_iter()
        .collect();
    let fields = [
        "path",
        "project_id",
        "file_uuid",
        "filename",
        "duration",
        "sample_rate",
        "channels",
        "file_size",
        "source_fingerprint",
        "peaks_json",
        "waveform_fingerprint",
        "waveform_version",
        "tags",
        "created_at",
        "updated_at",
    ];
    let select = fields
        .map(|name| {
            format!(
                "'{name}',{}",
                if columns.contains(name) { name } else { "NULL" }
            )
        })
        .join(",");
    let rows = json_query(
        db,
        &format!("SELECT json_object('id',rowid,{select}) FROM files_legacy_v2 ORDER BY rowid"),
        &[],
    )?;
    let mut uuids = HashSet::new();
    let mut paths = HashSet::new();
    for row in rows {
        let path = as_text(&row, "path");
        if path.is_empty() {
            continue;
        }
        let project = project_id(
            row["project_id"]
                .as_str()
                .filter(|name| !name.is_empty())
                .unwrap_or("default"),
        );
        db.query("INSERT OR IGNORE INTO projects(id,name,description) VALUES (?,?,'Migrated legacy project')",
            &[Text(&project),Text(&project)])?;
        let mut key = physical_key(path)?;
        while !paths.insert((project.clone(), key.clone())) {
            key.push_str(&format!("#legacy-{}", row["id"]));
        }
        let mut uuid = row["file_uuid"]
            .as_str()
            .filter(|uuid| !uuid.is_empty())
            .map_or_else(|| uuid(&project, &key), String::from);
        if !uuids.insert(uuid.clone()) {
            uuid = Uuid::new_v4().to_string();
            uuids.insert(uuid.clone());
        }
        let fingerprint = row["source_fingerprint"].as_str().map_or_else(
            || {
                crate::native_render::fingerprint(Path::new(path))
                    .unwrap_or_else(|_| format!("{:x}", Sha256::digest(b"missing")))
            },
            String::from,
        );
        db.query("INSERT INTO files(file_uuid,path,canonical_path,project_id,filename,duration,
            sample_rate,channels,file_size,source_fingerprint,peaks_json,waveform_fingerprint,waveform_version,
            tags,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,COALESCE(?,CURRENT_TIMESTAMP),COALESCE(?,CURRENT_TIMESTAMP))",
            &[Text(&uuid),Text(path),Text(&key),Text(&project),
                Text(row["filename"].as_str().unwrap_or_else(|| filename(path))),
                Real(row["duration"].as_f64().unwrap_or_default()),number(&row,"sample_rate"),
                number(&row,"channels"),number(&row,"file_size"),Text(&fingerprint),
                optional(&row,"peaks_json"),optional(&row,"waveform_fingerprint"),number(&row,"waveform_version"),
                Text(row["tags"].as_str().unwrap_or("[]")),optional(&row,"created_at"),optional(&row,"updated_at")])?;
        for kind in KINDS {
            let state = if kind == "waveform" && valid_peaks(&row) {
                "stale"
            } else {
                "pending"
            };
            db.query("INSERT OR REPLACE INTO file_artifacts(project_id,file_uuid,kind,state,source_fingerprint)
                VALUES (?,?,?,?,?)", &[Text(&project),Text(&uuid),Text(kind),Text(state),Text(&fingerprint)])?;
        }
    }
    db.exec("DROP TABLE files_legacy_v2")?;
    db.exec(&base)
}

fn as_text<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}

fn optional<'a>(row: &'a Value, key: &str) -> Parameter<'a> {
    row[key].as_str().map_or(Null, Text)
}

fn number(row: &Value, key: &str) -> Parameter<'static> {
    Integer(row[key].as_i64().unwrap_or_default())
}

fn filename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn valid_peaks(row: &Value) -> bool {
    serde_json::from_str::<Vec<f64>>(as_text(row, "peaks_json"))
        .is_ok_and(|peaks| !peaks.is_empty())
}

fn tags(row: &Value) -> Vec<Value> {
    serde_json::from_str(as_text(row, "tags")).unwrap_or_default()
}

fn metadata_score(row: &Value) -> (bool, bool, bool, i64, &str) {
    (
        row["duration"].as_f64().unwrap_or_default() > 0.0,
        row["sample_rate"].as_i64().unwrap_or_default() > 0,
        row["channels"].as_i64().unwrap_or_default() > 0,
        row["file_size"].as_i64().unwrap_or_default(),
        as_text(row, "updated_at"),
    )
}

fn row_score<'a>(row: &'a Value, artifacts: Option<&Vec<&Value>>) -> impl Ord + 'a {
    let ready = |vector: bool| {
        artifacts
            .into_iter()
            .flatten()
            .filter(|artifact| {
                artifact["state"] == "ready" && (!vector || artifact["kind"] != "waveform")
            })
            .count()
    };
    let (duration, rate, channels, size, modified) = metadata_score(row);
    (
        ready(true),
        ready(false),
        valid_peaks(row),
        duration,
        rate,
        channels,
        tags(row).len(),
        size,
        modified,
        std::cmp::Reverse(row["id"].as_i64().unwrap_or_default()),
    )
}

fn stored_path<'a>(old: &'a str, key: &'a str) -> &'a str {
    if cfg!(windows)
        || old.starts_with(r"\\")
        || old.starts_with("//")
        || old.as_bytes().get(1) == Some(&b':')
    {
        old
    } else {
        key
    }
}

pub(super) fn merge_aliases(db: &Connection) -> Result<()> {
    let rows = json_query(db,"SELECT json_object('id',id,'file_uuid',file_uuid,'path',path,'canonical_path',canonical_path,
        'project_id',project_id,'filename',filename,'duration',duration,'sample_rate',sample_rate,'channels',channels,
        'file_size',file_size,'source_fingerprint',source_fingerprint,'peaks_json',peaks_json,'waveform_fingerprint',
        waveform_fingerprint,'waveform_version',waveform_version,'tags',tags,'created_at',created_at,'updated_at',updated_at)
        FROM files ORDER BY id", &[])?;
    let artifacts = json_query(db,"SELECT json_object('file_uuid',file_uuid,'kind',kind,'state',state,
        'source_fingerprint',source_fingerprint,'engine_fingerprint',engine_fingerprint,'error_code',error_code,
        'error_message',error_message,'updated_at',updated_at) FROM file_artifacts", &[])?;
    let mut by_uuid: HashMap<&str, Vec<&Value>> = HashMap::new();
    for artifact in &artifacts {
        by_uuid
            .entry(as_text(artifact, "file_uuid"))
            .or_default()
            .push(artifact);
    }
    let mut groups = BTreeMap::<(&str, String), Vec<&Value>>::new();
    let nonce = id();
    for row in &rows {
        let mut key = physical_key(as_text(row, "path"))?;
        let current = as_text(row, "canonical_path");
        if key.is_empty() {
            key = current.to_owned();
        }
        if key != current {
            db.query(
                "UPDATE files SET canonical_path=? WHERE id=?",
                &[
                    Text(&format!("soundbot-migration:{nonce}:{}", row["id"])),
                    number(row, "id"),
                ],
            )?;
        }
        groups
            .entry((as_text(row, "project_id"), key))
            .or_default()
            .push(row);
    }
    let mut dirty = HashSet::new();
    for ((project, key), mut group) in groups {
        if let [row] = group.as_slice() {
            if key != as_text(row, "canonical_path") {
                db.query(
                    "UPDATE files SET canonical_path=?,updated_at=CURRENT_TIMESTAMP WHERE id=?",
                    &[Text(&key), number(row, "id")],
                )?;
            }
            continue;
        }
        group.sort_by(|left, right| {
            row_score(right, by_uuid.get(as_text(right, "file_uuid")))
                .cmp(&row_score(left, by_uuid.get(as_text(left, "file_uuid"))))
        });
        let survivor = group[0];
        let survivor_id = as_text(survivor, "file_uuid");
        let metadata = group
            .iter()
            .rev()
            .max_by_key(|row| (metadata_score(row), std::cmp::Reverse(row["id"].as_i64())))
            .copied()
            .unwrap_or(survivor);
        let peaks = group
            .iter()
            .find(|row| valid_peaks(row))
            .copied()
            .unwrap_or(&Value::Null);
        let mut all_tags = Vec::new();
        for tag in group.iter().flat_map(|row| tags(row)) {
            if !all_tags.contains(&tag) {
                all_tags.push(tag);
            }
        }
        for row in &group[1..] {
            db.query("DELETE FROM files WHERE id=?", &[number(row, "id")])?;
        }
        let path = stored_path(as_text(metadata, "path"), &key);
        let fingerprint = peaks["source_fingerprint"]
            .as_str()
            .or(metadata["source_fingerprint"].as_str())
            .or(survivor["source_fingerprint"].as_str())
            .map_or(Null, Text);
        db.query("UPDATE files SET path=?,canonical_path=?,filename=?,duration=?,sample_rate=?,channels=?,file_size=?,
            source_fingerprint=?,peaks_json=?,waveform_fingerprint=?,waveform_version=?,tags=?,
            created_at=COALESCE(?,CURRENT_TIMESTAMP),updated_at=COALESCE(?,CURRENT_TIMESTAMP) WHERE id=?",
            &[Text(path),Text(&key),Text(metadata["filename"].as_str().filter(|name| !name.is_empty()).unwrap_or_else(|| filename(path))),
                Real(metadata["duration"].as_f64().unwrap_or_default()),number(metadata,"sample_rate"),number(metadata,"channels"),
                number(metadata,"file_size"),fingerprint,optional(peaks,"peaks_json"),optional(peaks,"waveform_fingerprint"),
                number(peaks,"waveform_version"),Text(&serde_json::to_string(&all_tags)?),
                group.iter().filter_map(|row| row["created_at"].as_str()).min().map_or(Null,Text),
                group.iter().filter_map(|row| row["updated_at"].as_str()).max().map_or(Null,Text),number(survivor,"id")])?;
        let candidates = || {
            group.iter().flat_map(|row| {
                by_uuid
                    .get(as_text(row, "file_uuid"))
                    .into_iter()
                    .flatten()
                    .copied()
            })
        };
        for kind in KINDS {
            let items = || candidates().filter(|artifact| artifact["kind"] == kind);
            let other_ready = |artifact: &Value| {
                artifact["state"] == "ready" && artifact["file_uuid"] != survivor_id
            };
            if kind != "waveform" && items().any(other_ready) {
                dirty.insert((project, kind));
            }
            let chosen = items()
                .max_by_key(|artifact| {
                    let rank = ["pending", "failed", "stale", "processing", "ready"]
                        .iter()
                        .position(|state| artifact["state"] == *state);
                    (
                        rank,
                        artifact["file_uuid"] == survivor_id,
                        as_text(artifact, "updated_at"),
                    )
                })
                .unwrap_or(&Value::Null);
            let (state, engine, code, message) = if kind == "waveform" && !peaks.is_null() {
                ("ready", optional(peaks, "waveform_fingerprint"), Null, Null)
            } else if kind != "waveform" && other_ready(chosen) {
                (
                    "stale",
                    optional(chosen, "engine_fingerprint"),
                    Text("path_alias_uuid_merged"),
                    Text("Vector must be recreated under the surviving file UUID"),
                )
            } else {
                (
                    chosen["state"].as_str().unwrap_or("pending"),
                    optional(chosen, "engine_fingerprint"),
                    optional(chosen, "error_code"),
                    optional(chosen, "error_message"),
                )
            };
            db.query("INSERT INTO file_artifacts(project_id,file_uuid,kind,state,source_fingerprint,
                engine_fingerprint,error_code,error_message) VALUES (?,?,?,?,?,?,?,?)
                ON CONFLICT(project_id,file_uuid,kind) DO UPDATE SET state=excluded.state,source_fingerprint=excluded.source_fingerprint,
                engine_fingerprint=excluded.engine_fingerprint,error_code=excluded.error_code,error_message=excluded.error_message,
                updated_at=CURRENT_TIMESTAMP", &[Text(project),Text(survivor_id),Text(kind),Text(state),
                chosen["source_fingerprint"].as_str().map_or(fingerprint,Text),engine,code,message])?;
        }
    }
    for (project, kind) in dirty {
        db.query("UPDATE index_manifests SET state='stale',revision=revision+1,updated_at=CURRENT_TIMESTAMP WHERE project_id=? AND kind=?",
            &[Text(project),Text(kind)])?;
    }
    merge_folders(db)
}

fn merge_folders(db: &Connection) -> Result<()> {
    let rows = json_query(
        db,
        "SELECT json_object('id',id,'project',project_id,'path',folder_path,'group',user_folder_id,
        'name',folder_name,'count',file_count) FROM imported_folder_mappings ORDER BY id",
        &[],
    )?;
    let mut groups = BTreeMap::<(&str, String), Vec<&Value>>::new();
    let nonce = id();
    for row in &rows {
        let path = as_text(row, "path");
        let key = physical_key(path)?;
        if key.is_empty() {
            continue;
        }
        if stored_path(path, &key) != path {
            db.query(
                "UPDATE imported_folder_mappings SET folder_path=? WHERE id=?",
                &[
                    Text(&format!("soundbot-migration:{nonce}:{}", row["id"])),
                    number(row, "id"),
                ],
            )?;
        }
        groups
            .entry((as_text(row, "project"), key))
            .or_default()
            .push(row);
    }
    for ((_, key), mut group) in groups {
        group.sort_by_key(|row| {
            std::cmp::Reverse((
                !as_text(row, "group").is_empty(),
                row["count"].as_i64().unwrap_or_default(),
                std::cmp::Reverse(row["id"].as_i64().unwrap_or_default()),
            ))
        });
        let winner = group[0];
        for row in &group[1..] {
            db.query(
                "DELETE FROM imported_folder_mappings WHERE id=?",
                &[number(row, "id")],
            )?;
        }
        let path = stored_path(as_text(winner, "path"), &key);
        let name = winner["name"]
            .as_str()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| filename(path));
        let count = group
            .iter()
            .filter_map(|row| row["count"].as_i64())
            .max()
            .unwrap_or_default();
        db.query("UPDATE imported_folder_mappings SET folder_path=?,folder_name=?,file_count=? WHERE id=?",
            &[Text(path),Text(name),Integer(count),number(winner,"id")])?;
    }
    Ok(())
}
