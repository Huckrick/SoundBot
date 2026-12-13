// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashSet;
use std::{fs, path::Path};

use crate::library::{Library, display_path, json_query};
use crate::native_media::Media;
use crate::sqlite::Parameter::Text;
use anyhow::{Context, Result};
use serde_json::{Value, json};

pub(crate) fn entry(
    path: &Path,
    reason: &str,
    eligible: bool,
    requested: Option<&HashSet<&str>>,
) -> Result<Option<Value>> {
    let info = match path.symlink_metadata() {
        Ok(info) if info.is_file() => info,
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let name = display_path(path)?;
    let removed = eligible
        && requested.is_some_and(|paths| paths.contains(name.as_str()))
        && fs::remove_file(path).is_ok();
    Ok(Some(
        json!({"path":name,"bytes":info.len(),"reason":reason,"eligible":eligible,"removed":removed}),
    ))
}

pub(crate) fn collect(
    library: &Library,
    media: &Media,
    requested: Option<&HashSet<&str>>,
) -> Result<Value> {
    let db = library.connect()?;
    let mut files = media.cleanup(requested)?;
    let profile = library
        .database()
        .parent()
        .and_then(Path::parent)
        .context("Missing profile")?;
    let cache = profile.join("cache/automation");
    let clean_artifacts = || -> Result<Vec<Value>> {
        let mut files = Vec::new();
        let artifacts=json_query(&db,"SELECT json_object('id',a.id,'path',a.path,'in_use',json(CASE WHEN EXISTS (
        SELECT 1 FROM automation_jobs w JOIN jobs j ON j.id=w.job_id WHERE w.workflow_id=a.workflow_id
        AND j.state IN ('pending','running')) THEN 'true' ELSE 'false' END)) FROM automation_artifacts a",&[])?;
        for row in artifacts {
            let Some(path) = row["path"].as_str().map(Path::new) else {
                continue;
            };
            if path.parent() != Some(cache.as_path())
                || path.extension().is_none_or(|extension| extension != "wav")
            {
                continue;
            }
            if !path.canonicalize().is_ok_and(|path| {
                profile.canonicalize().is_ok_and(|profile| {
                    path.parent() == Some(profile.join("cache/automation").as_path())
                })
            }) {
                continue;
            }
            if let Some(file) = entry(
                path,
                "自动化试听与渲染缓存",
                row["in_use"] == false,
                requested,
            )? {
                if file["removed"] == true {
                    db.query(
                        "DELETE FROM automation_artifacts WHERE id=?",
                        &[Text(row["id"].as_str().unwrap_or_default())],
                    )?;
                }
                files.push(file);
            }
        }
        Ok(files)
    };
    files.extend(if requested.is_some() {
        db.transaction(clean_artifacts)?
    } else {
        clean_artifacts()?
    });
    let has = |table| -> Result<bool> {
        Ok(db.query(
            "SELECT name FROM sqlite_schema WHERE type='table' AND name=?",
            &[Text(table)],
        )? == [table])
    };
    let backups = if has("wwise_backups")? {
        json_query(
            &db,
            "SELECT json_object('id',id,'target',target,'created_at',created_at)
            FROM wwise_backups ORDER BY created_at DESC LIMIT 200",
            &[],
        )?
    } else {
        Vec::new()
    };
    let recovery = if has("render_files")? {
        let staged = json_query(
            &db,
            "SELECT json_object('path',path) FROM render_files WHERE state='orphan'",
            &[],
        )?;
        for row in staged {
            let Some(path) = row["path"]
                .as_str()
                .map(Path::new)
                .filter(|path| path.is_absolute())
            else {
                continue;
            };
            let safe = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix(".soundbot-"))
                .and_then(|name| {
                    name.strip_suffix(".wav.part")
                        .or_else(|| name.strip_suffix(".f32.part"))
                })
                .is_some_and(|id| crate::automation_security::valid_hex(id, 32));
            if safe && let Some(file) = entry(path, "未完成的音频暂存", true, requested)? {
                if file["removed"] == true {
                    db.query(
                        "DELETE FROM render_files WHERE path=? AND state='orphan'",
                        &[Text(row["path"].as_str().unwrap_or_default())],
                    )?;
                }
                files.push(file);
            }
        }
        json_query(
            &db,
            "SELECT json_object('target',target,'backup',backup) FROM render_files WHERE state='replacing'",
            &[],
        )?
    } else {
        Vec::new()
    };
    Ok(json!({"files":files,"backups":backups,"recovery":recovery}))
}
