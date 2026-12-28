// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};
use icu_normalizer::ComposingNormalizer;
use serde_json::{Value, json};

use super::{
    Library, Probed, candidate, canonical_file, display_path, id, insert_job, json_query,
    native_probe, path_key, save_asset,
};
use crate::catalog::folder_bounds;
use crate::import;
use crate::search_text::fold;
use crate::sqlite::Connection;
use crate::sqlite::Parameter::{Integer, Null, Text};

impl Library {
    pub fn project(&self, project: &str) -> Result<Option<Value>> {
        Ok(json_query(
            &self.connect()?,
            "SELECT json_object('id',p.id,'name',p.name,'description',p.description,
            'temp_dir',p.temp_dir,'settings',json(coalesce(p.settings_json,'{}')),
            'created_at',p.created_at,'updated_at',p.updated_at,
            'file_count',(SELECT count(*) FROM files WHERE project_id=p.id))
            FROM projects p WHERE id=?",
            &[Text(project)],
        )?
        .pop())
    }

    pub fn switch_project(&self, project: &str) -> Result<Option<Value>> {
        let db = self.connect()?;
        db.transaction(|| {
            let names = db.query("SELECT name FROM projects WHERE id=?", &[Text(project)])?;
            let Some(name) = names.first() else {
                return Ok(None);
            };
            db.query(
                "INSERT INTO recent_projects(project_id) VALUES (?)
                ON CONFLICT(project_id) DO UPDATE SET opened_at=CURRENT_TIMESTAMP",
                &[Text(project)],
            )?;
            Ok(Some(
                json!({"success":true,"project_id":project,"project_name":name}),
            ))
        })
    }

    pub fn edit_project(&self, project: &str, payload: &Value) -> Result<bool> {
        let name = optional_text(payload, "name")?;
        let description = optional_text(payload, "description")?;
        ensure!(
            name.is_none_or(|name| !name.trim().is_empty()),
            "Project name is required"
        );
        let settings = match payload.get("settings") {
            Some(value) if !value.is_null() => {
                ensure!(value.is_object(), "Expected an object for project settings");
                Some(serde_json::to_string(value)?)
            }
            _ => None,
        };
        let changed = self.connect()?.query(
            "UPDATE projects SET name=coalesce(?,name),
            description=coalesce(?,description),settings_json=coalesce(?,settings_json),
            updated_at=CURRENT_TIMESTAMP WHERE id=? RETURNING id",
            &[
                name.map_or(Null, Text),
                description.map_or(Null, Text),
                settings.as_deref().map_or(Null, Text),
                Text(project),
            ],
        )?;
        Ok(!changed.is_empty())
    }

    pub fn detach_project(&self, project: &str) -> Result<bool> {
        // Schema foreign keys remove catalog records and jobs atomically.
        // Source files are references and are never touched here.
        let removed = self.connect()?.query(
            "DELETE FROM projects WHERE id=? RETURNING id",
            &[Text(project)],
        )?;
        Ok(!removed.is_empty())
    }

    pub fn detach_source(&self, project: &str, source: &str) -> Result<Option<usize>> {
        let db = self.connect()?;
        db.transaction(|| {
            let roots = db.query(
                "SELECT canonical_path FROM library_sources WHERE id=? AND project_id=?",
                &[Text(source), Text(project)],
            )?;
            let Some(root) = roots.first() else {
                return Ok(None);
            };
            let files = db.query(
                "DELETE FROM files WHERE project_id=? AND imported_individually=0
                AND id IN (SELECT file_id FROM source_files WHERE source_id=?)
                AND NOT EXISTS (SELECT 1 FROM source_files WHERE file_id=files.id AND source_id<>?)
                RETURNING file_uuid",
                &[Text(project), Text(source), Text(source)],
            )?;
            unregister_sources(&db, project, &[(source.to_owned(), root.to_owned())])?;
            Ok(Some(files.len()))
        })
    }

    pub fn remove_folder(&self, project: &str, folder: &Path) -> Result<usize> {
        let key = folder_key(folder)?;
        let db = self.connect()?;
        db.transaction(|| remove_folder_items(&db, project, &key))
    }

    pub fn dismiss_folder(&self, project: &str, folder: &Path, remove: bool) -> Result<Value> {
        let key = folder_key(folder)?;
        let db = self.connect()?;
        let check = || {
            let (lower, upper) = folder_bounds(&key);
            let shared = !db.query("SELECT 'yes' WHERE EXISTS (
                SELECT 1 FROM library_sources WHERE project_id=? AND canonical_path<>?
                AND canonical_path>=? AND canonical_path<?
            ) OR 1 < (SELECT count(*) FROM library_sources WHERE project_id=? AND (
                canonical_path=? OR (recursive AND substr(?,1,length(rtrim(canonical_path,'/')||'/'))=rtrim(canonical_path,'/')||'/')
            )) OR EXISTS (
                SELECT 1 FROM files f WHERE f.project_id=? AND f.canonical_path>=? AND f.canonical_path<?
                AND EXISTS (SELECT 1 FROM source_files WHERE file_id=f.id LIMIT 1 OFFSET 1)
            )", &[Text(project),Text(&key),Text(&lower),Text(&upper),Text(project),Text(&key),Text(&key),
                    Text(project),Text(&lower),Text(&upper)])?.is_empty();
            let removed = if remove && !shared {
                remove_folder_items(&db, project, &key)?
            } else {
                0
            };
            Ok(json!({"shared":shared,"removed":removed}))
        };
        if remove {
            db.transaction(check)
        } else {
            check()
        }
    }

    pub fn relocate_asset(
        &self,
        project: &str,
        asset: &str,
        target: &Path,
    ) -> Result<Option<Value>> {
        let target = canonical_file(target)?;
        ensure!(
            import::supported_extension(&target),
            "Unsupported audio format"
        );
        let stat = fs::metadata(&target)?;
        let file = candidate(
            &target,
            stat.len(),
            import::unix_nanoseconds(stat.modified()?),
        )?;
        let fingerprint = super::fingerprint(&file);
        let probe = Probed {
            file,
            metadata: Some(native_probe(&target, &self.ucs)?),
            error: String::new(),
            fingerprint,
        };
        let db = self.connect()?;
        db.transaction(|| {
            let key = &probe.file.canonical;
            let rows = db.query("SELECT id FROM files WHERE project_id=? AND file_uuid=?",
                &[Text(project),Text(asset)])?;
            let row: i64 = rows.first().context("Asset not found")?.parse()?;
            if !db.query("SELECT id FROM files WHERE project_id=? AND canonical_path=? AND id<>?",
                &[Text(project),Text(key),Integer(row)])?.is_empty() {
                return Ok(None);
            }
            ensure!(crate::native_render::fingerprint(&target)? == probe.fingerprint,
                "Source changed while reading metadata");
            db.query("UPDATE files SET canonical_path=? WHERE id=?", &[Text(key),Integer(row)])?;
            save_asset(&db, project, &probe, false)?;
            db.query("DELETE FROM source_files WHERE file_id=? AND source_id IN (
                SELECT id FROM library_sources WHERE project_id=? AND (
                    substr(?,1,length(rtrim(canonical_path,'/')||'/'))<>rtrim(canonical_path,'/')||'/'
                    OR (NOT recursive AND instr(substr(?,length(rtrim(canonical_path,'/'))+2),'/')>0)
                ))", &[Integer(row),Text(project),Text(key),Text(key)])?;
            Ok(Some(json!({"updated":1})))
        })
    }

    pub fn relocate_source(
        &self,
        project: &str,
        source: &str,
        target: &Path,
    ) -> Result<Option<Value>> {
        let target = canonical_file(target)?;
        ensure!(target.is_dir(), "Destination folder is unavailable");
        let display = display_path(&target)?;
        let new = path_key(&target)?;
        let db = self.connect()?;
        db.transaction(|| {
            let sources = db.query_map("SELECT path,canonical_path FROM library_sources WHERE project_id=? AND id=?",
                &[Text(project),Text(source)],|row| Ok((row.text(0)?,row.text(1)?)))?;
            let (old_display, old) = sources.first().context("Source folder not found")?;
            let job = id();
            if old == &new {
                insert_job(&db, &job, project, Some(source), &[], Some(&display))?;
                return Ok(Some(json!({"updated":0,"job_id":job})));
            }
            let (lower, upper) = folder_bounds(old);
            let (prefix, _) = folder_bounds(&new);
            ensure!(!new.starts_with(&lower) && !old.starts_with(&prefix),
                "Choose a destination outside the original source folder");
            let suffix = Integer(lower.chars().count() as i64 + 1);
            let scope = [Text(project),Text(&lower),Text(&upper)];
            if !db.query("SELECT 'yes' FROM files a JOIN files b ON b.project_id=a.project_id
                AND b.canonical_path=?||substr(a.canonical_path,?)
                WHERE a.project_id=? AND a.canonical_path>=? AND a.canonical_path<?
                UNION ALL SELECT 'yes' FROM library_sources a JOIN library_sources b ON b.project_id=a.project_id
                AND b.canonical_path=CASE WHEN a.canonical_path=? THEN ? ELSE ?||substr(a.canonical_path,?) END
                WHERE a.project_id=? AND (a.canonical_path=? OR (a.canonical_path>=? AND a.canonical_path<?)) LIMIT 1",
                &[Text(&prefix),suffix,scope[0],scope[1],scope[2],Text(old),Text(&new),Text(&prefix),suffix,
                    scope[0],Text(old),scope[1],scope[2]])?.is_empty() {
                return Ok(None);
            }
            let display_prefix = format!("{}{}", display.trim_end_matches(['/', '\\']), std::path::MAIN_SEPARATOR);
            let moved = db.query("UPDATE files SET path=?||substr(canonical_path,?),
                canonical_path=?||substr(canonical_path,?),updated_at=CURRENT_TIMESTAMP
                WHERE project_id=? AND canonical_path>=? AND canonical_path<? RETURNING id",
                &[Text(&display_prefix),suffix,Text(&prefix),suffix,scope[0],scope[1],scope[2]])?.len();
            for table in ["library_exclusions", "library_excluded_folders"] {
                db.query(&format!("INSERT OR IGNORE INTO {table}(project_id,canonical_path)
                    SELECT project_id,?||substr(canonical_path,?) FROM {table}
                    WHERE project_id=? AND canonical_path>=? AND canonical_path<?"),
                    &[Text(&prefix),suffix,scope[0],scope[1],scope[2]])?;
                db.query(&format!("DELETE FROM {table} WHERE project_id=? AND canonical_path>=? AND canonical_path<?"), &scope)?;
            }
            db.query("UPDATE jobs SET state='cancelled',stage='paused',cancel_requested=1,updated_at=CURRENT_TIMESTAMP
                WHERE state IN ('pending','running') AND id IN (SELECT job_id FROM catalog_imports WHERE source_id IN (
                SELECT id FROM library_sources WHERE project_id=? AND (canonical_path=? OR (canonical_path>=? AND canonical_path<?))))",
                &[scope[0],Text(old),scope[1],scope[2]])?;
            db.query("UPDATE library_sources SET path=?||substr(canonical_path,?),canonical_path=?||substr(canonical_path,?)
                WHERE project_id=? AND canonical_path>=? AND canonical_path<?",
                &[Text(&display_prefix),suffix,Text(&prefix),suffix,scope[0],scope[1],scope[2]])?;
            db.query("UPDATE library_sources SET path=?,canonical_path=? WHERE project_id=? AND id=?",
                &[Text(&display),Text(&new),Text(project),Text(source)])?;
            let previous_prefix = format!("{}/",old_display.trim_end_matches(['/', '\\']).replace(std::path::MAIN_SEPARATOR, "/"));
            let prefix_length = Integer(previous_prefix.chars().count() as i64);
            db.query("UPDATE import_directories SET path=CASE WHEN path=? THEN ? ELSE ?||substr(path,?+1) END
                WHERE (path=? OR replace(substr(path,1,?),char(92),'/')=?)
                AND job_id IN (SELECT i.job_id FROM catalog_imports i JOIN jobs j ON j.id=i.job_id
                WHERE i.source_id IS NOT NULL AND j.project_id=? AND j.state<>'completed')",
                &[Text(old_display),Text(&display),Text(&display_prefix),prefix_length,Text(old_display),
                    prefix_length,Text(&previous_prefix),Text(project)])?;
            insert_job(&db, &job, project, Some(source), &[], Some(&display))?;
            Ok(Some(json!({"updated":moved,"job_id":job})))
        })
    }

    pub fn edit_group(&self, project: &str, group: &str, patch: &Value) -> Result<bool> {
        let name = optional_text(patch, "name")?;
        let description = optional_text(patch, "description")?;
        let color = optional_text(patch, "color")?;
        let order = patch
            .get("sort_order")
            .filter(|value| !value.is_null())
            .map(|value| value.as_i64().context("Invalid group order"))
            .transpose()?;
        ensure!(
            name.is_none_or(|name| !name.trim().is_empty()),
            "Group name is required"
        );
        let updated = self.connect()?.query(
            "UPDATE user_folders SET
            name=coalesce(?,name),description=coalesce(?,description),color=coalesce(?,color),
            sort_order=coalesce(?,sort_order),updated_at=CURRENT_TIMESTAMP
            WHERE project_id=? AND id=? RETURNING id",
            &[
                name.map_or(Null, Text),
                description.map_or(Null, Text),
                color.map_or(Null, Text),
                order.map_or(Null, Integer),
                Text(project),
                Text(group),
            ],
        )?;
        Ok(!updated.is_empty())
    }

    pub fn detach_group(&self, project: &str, group: &str) -> Result<bool> {
        let removed = self.connect()?.query(
            "DELETE FROM user_folders WHERE project_id=? AND id=? RETURNING id",
            &[Text(project), Text(group)],
        )?;
        Ok(!removed.is_empty())
    }

    pub fn add_tag_folder(&self, project: &str, name: &str) -> Result<Option<Value>> {
        let name = ComposingNormalizer::new_nfc().normalize(name.trim());
        ensure!(
            !name.is_empty() && name.chars().count() <= 100 && !name.chars().any(char::is_control),
            "Invalid tag folder name"
        );
        let folder = id();
        let rows = self.connect()?.query("INSERT INTO library_tag_folders(project_id,id,name,name_key)
            SELECT id,?,?,? FROM projects WHERE id=? ON CONFLICT(project_id,name_key) DO NOTHING RETURNING id",
            &[Text(&folder),Text(&name),Text(&fold(&name)),Text(project)])?;
        Ok((!rows.is_empty()).then(|| json!({"id":folder,"name":name})))
    }

    pub fn rename_tag_folder(&self, project: &str, folder: &str, name: &str) -> Result<Option<Value>> {
        let name = ComposingNormalizer::new_nfc().normalize(name.trim());
        ensure!(
            !name.is_empty() && name.chars().count() <= 100 && !name.chars().any(char::is_control),
            "Invalid tag folder name"
        );
        let name_key = fold(&name);
        let db = self.connect()?;
        db.transaction(|| {
            let updated = db.query(
                "UPDATE OR IGNORE library_tag_folders SET name=?, name_key=?
                 WHERE project_id=? AND id=? RETURNING id",
                &[Text(&name), Text(&name_key), Text(project), Text(folder)],
            )?;
            if !updated.is_empty() {
                return Ok(Some(json!({"id": folder, "name": name})));
            }
            let existing = db.query(
                "SELECT id FROM library_tag_folders WHERE project_id=? AND id=?",
                &[Text(project), Text(folder)],
            )?;
            Ok(existing.is_empty().then_some(Value::Null))
        })
    }

    pub fn detach_tag_folder(&self, project: &str, folder: &str) -> Result<bool> {
        let rows = self.connect()?.query(
            "DELETE FROM library_tag_folders WHERE project_id=? AND id=? RETURNING id",
            &[Text(project), Text(folder)],
        )?;
        Ok(!rows.is_empty())
    }

    pub fn place_tag(&self, project: &str, tag: &str, folder: Option<&str>) -> Result<bool> {
        ensure!((1..=200).contains(&tag.chars().count()), "Invalid tag");
        let db = self.connect()?;
        if let Some(folder) = folder {
            let placed = db.query("INSERT INTO library_tag_folder_tags(project_id,tag,folder_id)
                SELECT project_id,?,id FROM library_tag_folders WHERE project_id=? AND id=?
                ON CONFLICT(project_id,tag) DO UPDATE SET folder_id=excluded.folder_id RETURNING tag",
                &[Text(tag),Text(project),Text(folder)])?;
            Ok(!placed.is_empty())
        } else {
            db.query(
                "DELETE FROM library_tag_folder_tags WHERE project_id=? AND tag=?",
                &[Text(project), Text(tag)],
            )?;
            Ok(true)
        }
    }
}

fn optional_text<'a>(object: &'a Value, key: &str) -> Result<Option<&'a str>> {
    object
        .get(key)
        .filter(|value| !value.is_null())
        .map(|value| value.as_str().context("Expected a string"))
        .transpose()
}

pub(crate) fn folder_key(path: &Path) -> Result<String> {
    ensure!(path.is_absolute(), "An absolute folder path is required");
    let mut physical = PathBuf::new();
    for component in path.components() {
        if component == Component::ParentDir {
            physical.pop();
        } else {
            physical.push(component.as_os_str());
            if matches!(component, Component::Normal(_))
                && let Ok(resolved) = physical.canonicalize()
            {
                physical = resolved;
            }
        }
    }
    path_key(&physical)
}

fn remove_folder_items(db: &Connection, project: &str, key: &str) -> Result<usize> {
    let (lower, upper) = folder_bounds(key);
    let subtree = [Text(project), Text(&lower), Text(&upper)];
    db.query(
        "INSERT OR IGNORE INTO library_excluded_folders(project_id,canonical_path) VALUES (?,?)",
        &[Text(project), Text(key)],
    )?;
    let removed = db.query_map(
        "DELETE FROM files WHERE project_id=? AND canonical_path>=? AND canonical_path<? RETURNING 1",
        &subtree,
        |_| Ok(()),
    )?;
    let sources = db.query_map(
        "SELECT id,canonical_path FROM library_sources WHERE project_id=?
        AND (canonical_path=? OR (canonical_path>=? AND canonical_path<?))",
        &[Text(project), Text(key), Text(&lower), Text(&upper)],
        |row| Ok((row.text(0)?, row.text(1)?)),
    )?;
    unregister_sources(db, project, &sources)?;
    Ok(removed.len())
}

fn unregister_sources(db: &Connection, project: &str, sources: &[(String, String)]) -> Result<()> {
    if sources.is_empty() {
        return Ok(());
    }
    let roots: std::collections::HashSet<&str> =
        sources.iter().map(|(_, root)| root.as_str()).collect();
    let mappings = db.query_map(
        "SELECT CAST(id AS TEXT),folder_path FROM imported_folder_mappings WHERE project_id=?",
        &[Text(project)],
        |row| Ok((row.text(0)?, row.text(1)?)),
    )?;
    for (row, mapped) in mappings {
        if folder_key(Path::new(&mapped)).is_ok_and(|key| roots.contains(key.as_str())) {
            db.query(
                "DELETE FROM imported_folder_mappings WHERE id=? AND project_id=?",
                &[Integer(row.parse()?), Text(project)],
            )?;
        }
    }
    for (source, _) in sources {
        db.query(
            "DELETE FROM jobs WHERE id IN (SELECT job_id FROM catalog_imports WHERE source_id=?)",
            &[Text(source)],
        )?;
        db.query(
            "DELETE FROM library_sources WHERE project_id=? AND id=?",
            &[Text(project), Text(source)],
        )?;
    }
    Ok(())
}
