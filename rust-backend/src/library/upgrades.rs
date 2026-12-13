// SPDX-License-Identifier: GPL-3.0-or-later

use super::{id, mutations::folder_key};
use crate::catalog::folder_bounds;
use crate::sqlite::{
    Connection,
    Parameter::{Null, Text},
};
use anyhow::Result;
use std::path::Path;

pub(super) fn catalog(db: &Connection, old: i64) -> Result<()> {
    if old < 4 {
        if old >= 2 {
            db.exec(
                "ALTER TABLE files ADD COLUMN title TEXT NOT NULL DEFAULT '';
            ALTER TABLE files ADD COLUMN description TEXT NOT NULL DEFAULT '';
            ALTER TABLE files ADD COLUMN user_title TEXT;
            ALTER TABLE files ADD COLUMN user_description TEXT;
            ALTER TABLE files ADD COLUMN keywords TEXT NOT NULL DEFAULT '';
            ALTER TABLE files ADD COLUMN library_name TEXT NOT NULL DEFAULT '';
            ALTER TABLE files ADD COLUMN ucs TEXT NOT NULL DEFAULT '';
            ALTER TABLE files ADD COLUMN format TEXT NOT NULL DEFAULT '';
            ALTER TABLE files ADD COLUMN mtime_ns INTEGER;
            ALTER TABLE files ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE files ADD COLUMN missing INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE files ADD COLUMN probe_error TEXT;",
            )?;
        }
        let rows = db.query_map("SELECT file_uuid,filename FROM files", &[], |row| {
            Ok((row.text(0)?, row.text(1)?))
        })?;
        for (uuid, name) in rows {
            let extension = Path::new(&name)
                .extension()
                .and_then(|extension| extension.to_str())
                .unwrap_or_default();
            db.query(
                "UPDATE files SET format=? WHERE file_uuid=?",
                &[Text(&extension.to_ascii_lowercase()), Text(&uuid)],
            )?;
        }
        db.exec(include_str!("../catalog_v4.sql"))?;
        db.exec("INSERT INTO library_search(rowid,name,description,keywords,tags,ucs,library,path)
            SELECT id,soundbot_terms(filename || ' ' || COALESCE(user_title,title)),
            soundbot_terms(COALESCE(user_description,description)),soundbot_terms(keywords),
            soundbot_terms(tags),soundbot_terms(ucs),soundbot_terms(library_name),soundbot_terms(path)
            FROM files;")?;
        let folders=db.query_map("SELECT project_id,folder_path,coalesce(user_folder_id,'') FROM imported_folder_mappings",
            &[],|row|Ok((row.text(0)?,row.text(1)?,row.text(2)?)))?;
        for (project, path, group) in folders {
            let Ok(key) = super::legacy::physical_key(&path) else {
                continue;
            };
            db.query("INSERT OR IGNORE INTO library_sources(id,project_id,path,canonical_path) VALUES(?,?,?,?)",
                &[Text(&id()),Text(&project),Text(&path),Text(&key)])?;
            let (lower, upper) = folder_bounds(&key);
            let args = [Text(&project), Text(&key), Text(&lower), Text(&upper)];
            db.query("INSERT OR IGNORE INTO source_files SELECT s.id,f.id,'' FROM library_sources s JOIN files f USING(project_id)
                WHERE s.project_id=? AND s.canonical_path=? AND f.canonical_path>=? AND f.canonical_path<?",&args)?;
            db.query("INSERT OR IGNORE INTO library_group_files SELECT g.id,sf.file_id FROM user_folders g
                JOIN library_sources s USING(project_id) JOIN source_files sf ON sf.source_id=s.id
                WHERE s.project_id=? AND s.canonical_path=? AND g.id=?", &[args[0],args[1],
                    if group.is_empty(){Null}else{Text(&group)}])?;
        }
    }
    if old < 5 {
        if old >= 2 {
            db.exec(
                "ALTER TABLE files ADD COLUMN imported_individually INTEGER NOT NULL DEFAULT 1;",
            )?;
        }
        db.exec("UPDATE files SET imported_individually=0 WHERE id IN (SELECT file_id FROM source_files);")?;
        let explicit=db.query_map("SELECT j.project_id,item.value FROM catalog_imports i JOIN jobs j ON j.id=i.job_id
            JOIN json_each(i.files_json) item ON item.key<i.discovered WHERE i.source_id IS NULL AND NOT EXISTS (
                SELECT 1 FROM import_failures WHERE job_id=i.job_id AND path=item.value)",
            &[],|row|Ok((row.text(0)?,row.text(1)?)))?;
        for (project, path) in explicit {
            let Ok(key) = folder_key(Path::new(&path)) else {
                continue;
            };
            db.query("UPDATE files SET imported_individually=1 WHERE project_id=? AND canonical_path=? AND imported_individually=0",
                &[Text(&project),Text(&key)])?;
        }
    }
    if old < 6 {
        db.exec(include_str!("../categories_v6.sql"))?;
    }
    if old < 7 {
        db.exec(include_str!("../tag_folders_v7.sql"))?;
    }
    if old < 8 {
        db.exec(include_str!("../folder_exclusions_v8.sql"))?;
    }
    Ok(())
}
