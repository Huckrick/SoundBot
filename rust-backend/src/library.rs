// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::audio;
use crate::import::{self, ENTRY_BATCH, Entry};
use crate::sqlite::{Connection, Parameter, Parameter::*};

mod legacy;
mod mutations;
mod upgrades;

pub(crate) use mutations::folder_key;

const SCHEMA: &str = concat!(
    include_str!("schema_v9.sql"),
    include_str!("catalog_v4.sql"),
    include_str!("categories_v6.sql"),
    include_str!("tag_folders_v7.sql"),
    include_str!("folder_exclusions_v8.sql")
);
const AUTOMATION_SCHEMA: &str = include_str!("automation_v9.sql");

#[derive(Clone)]
pub struct Library {
    database: PathBuf,
    pub(crate) ucs: Arc<crate::ucs::Workbook>,
    _instance_lock: Arc<ProfileLock>,
}

struct ProfileLock(fs::File);

impl Drop for ProfileLock {
    fn drop(&mut self) {
        // Release explicitly even when an unrelated child is between fork and
        // exec and still holds the close-on-exec descriptor momentarily.
        let _ = self.0.unlock();
    }
}

#[derive(Deserialize)]
pub struct ImportRequest {
    pub folder_path: Option<String>,
    pub file_paths: Option<Vec<String>>,
    #[serde(default = "recursive_default")]
    pub recursive: bool,
}

#[derive(Deserialize)]
pub struct CatalogUpdate {
    pub(crate) ids: Vec<String>,
    pub(crate) action: String,
    #[serde(default)]
    pub(crate) value: Value,
}

fn recursive_default() -> bool {
    true
}

struct Candidate {
    path: String,
    canonical: String,
    size: i64,
    modified: i64,
}

struct Probed {
    file: Candidate,
    metadata: Option<Value>,
    error: String,
    fingerprint: String,
}

struct ImportBatch {
    files: Vec<Probed>,
    failures: Vec<(String, String)>,
    directories: Vec<String>,
}

const JOB_JSON: &str = "json_object('id',j.id,'project_id',j.project_id,'kind',j.kind,
    'state',j.state,'stage',j.stage,'processed',j.processed,'total',j.total,
    'cancel_requested',json(CASE WHEN j.cancel_requested THEN 'true' ELSE 'false' END),
    'error_code',j.error_code,'error_message',j.error_message,'created_at',j.created_at,
    'updated_at',j.updated_at,'discovered',i.discovered,'imported',i.imported,
    'unchanged',i.unchanged,'failures',i.failures,'source_id',i.source_id)";

impl Library {
    pub fn open(data: &Path) -> Result<Self> {
        ensure!(
            data.is_absolute(),
            "Expected an absolute SoundBot data directory"
        );
        let directory = data.join("db");
        fs::create_dir_all(&directory)?;
        let lock = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("soundbot-native.lock"))?;
        lock.try_lock()
            .context("The Rust backend already owns this profile")?;
        let library = Self {
            database: directory.join("soundbot.db"),
            ucs: Arc::new(crate::ucs::Workbook::for_profile(data)),
            _instance_lock: Arc::new(ProfileLock(lock)),
        };
        let db = library.connect()?;
        library.initialize(&db)?;
        Ok(library)
    }

    pub fn database(&self) -> &Path {
        &self.database
    }

    pub fn playback_cache(&self) -> PathBuf {
        self.database.with_file_name("rust-playback-cache")
    }

    pub(crate) fn connect(&self) -> Result<Connection> {
        Connection::open_writer(&self.database)
    }

    fn initialize(&self, db: &Connection) -> Result<()> {
        let version = library_version(db)?;
        ensure!(
            version.is_none() || matches!(version, Some(0..=9)),
            "Unsupported SoundBot schema: {version:?}"
        );
        if let Some(old @ 0..=8) = version {
            let snapshot = self
                .database
                .with_file_name(format!("soundbot.db.pre-v{old}-to-v9.bak"));
            if !snapshot.exists() {
                let staging = snapshot.with_extension(format!("staging-{}", id()));
                let result = db
                    .query("VACUUM INTO ?", &[Text(unicode_path(&staging)?)])
                    .and_then(|_| verify_snapshot(&staging, old))
                    .and_then(|_| fs::rename(&staging, &snapshot).map_err(Into::into));
                if result.is_err() {
                    let _ = fs::remove_file(staging);
                }
                result?;
            } else {
                verify_snapshot(&snapshot, old)?;
            }
        }
        db.query("PRAGMA journal_mode=WAL", &[])?;
        db.transaction(|| {
            if version.is_none() {
                db.exec(SCHEMA)?;
                db.exec("INSERT INTO projects(id,name,description) VALUES ('default','默认工程','系统默认工程')")?;
            }
            if let Some(old @ 0..=7) = version {
                if old < 2 { legacy::rebuild(db)?; }
                if old < 3 { legacy::merge_aliases(db)?; }
                upgrades::catalog(db,old)?;
            }
            if version != Some(9) {
                db.exec(AUTOMATION_SCHEMA)?;
                db.exec("INSERT OR IGNORE INTO automation_settings VALUES ('enabled','false')")?;
                ensure!(db.query("PRAGMA quick_check", &[])? == ["ok"], "SQLite integrity check failed");
                db.exec("INSERT INTO schema_meta(key,value) VALUES ('schema_version','9')
                         ON CONFLICT(key) DO UPDATE SET value='9',updated_at=CURRENT_TIMESTAMP")?;
            }
            db.exec("UPDATE file_artifacts SET state='pending',error_code='interrupted',
                error_message='Previous process stopped during processing',updated_at=CURRENT_TIMESTAMP
                WHERE state='processing'")?;
            db.exec("UPDATE jobs SET state='failed',stage='interrupted',error_code='job_interrupted',
                error_message='Previous process stopped before the job completed',updated_at=CURRENT_TIMESTAMP
                WHERE state IN ('pending','running')")
        })
    }

    pub fn create_import(&self, project: &str, request: ImportRequest) -> Result<Value> {
        let db = self.connect()?;
        let folder = request.folder_path.filter(|value| !value.trim().is_empty());
        ensure!(
            folder.is_some() != request.file_paths.is_some(),
            "Provide a folder or a list of files"
        );
        let job = id();
        if let Some(folder) = folder {
            let root = canonical_file(Path::new(&folder))?;
            ensure!(root.is_dir(), "Import folder is unavailable");
            let display = display_path(&root)?;
            let key = path_key(&root)?;
            db.transaction(|| {
                db.query(
                    "DELETE FROM library_excluded_folders WHERE project_id=? AND canonical_path=?",
                    &[Text(project), Text(&key)],
                )?;
                let source = db.query(
                    "INSERT INTO library_sources(id,project_id,path,canonical_path,recursive)
                    VALUES (?,?,?,?,?) ON CONFLICT(project_id,canonical_path)
                    DO UPDATE SET path=excluded.path,recursive=excluded.recursive RETURNING id",
                    &[
                        Text(&id()),
                        Text(project),
                        Text(&display),
                        Text(&key),
                        Integer(i64::from(request.recursive)),
                    ],
                )?;
                insert_job(&db, &job, project, Some(&source[0]), &[], Some(&display))
            })?;
            return Ok(json!({"job_id":job,"task_id":job,"project_id":project,"state":"pending"}));
        }

        let paths = request.file_paths.context("Missing import files")?;
        ensure!(
            !paths.is_empty() && paths.len() <= 1_000,
            "Expected between 1 and 1000 files"
        );
        let mut accepted = Vec::new();
        let mut rejected = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for path in &paths {
            if !seen.insert(path) {
                continue;
            }
            let candidate = Path::new(path);
            if !candidate.is_absolute() || path.contains('\0') {
                rejected.push(json!({"path":path,"reason":"invalid_path"}));
            } else if !import::supported_extension(candidate) {
                rejected.push(json!({"path":path,"reason":"unsupported_format"}));
            } else {
                accepted.push(path.as_str());
            }
        }
        ensure!(
            !accepted.is_empty(),
            "No supported audio files were selected"
        );
        db.transaction(|| insert_job(&db, &job, project, None, &accepted, None))?;
        Ok(
            json!({"job_id":job,"task_id":job,"project_id":project,"state":"pending",
            "total":accepted.len(),"rejected":rejected}),
        )
    }

    pub fn create_project(&self, name: &str, description: &str) -> Result<Value> {
        ensure!(!name.trim().is_empty(), "Project name is required");
        let project = Uuid::new_v4().to_string();
        self.connect()?.query(
            "INSERT INTO projects(id,name,description) VALUES (?,?,?)",
            &[Text(&project), Text(name), Text(description)],
        )?;
        Ok(json!({"success":true,"project_id":project,"message":format!("工程 '{name}' 创建成功")}))
    }

    pub fn create_group(&self, project: &str, request: &Value) -> Result<Value> {
        let name = request["name"]
            .as_str()
            .filter(|name| !name.trim().is_empty())
            .context("Missing group name")?;
        let description = request["description"].as_str().unwrap_or("");
        let color = request["color"].as_str().unwrap_or("#3b82f6");
        let group = format!("folder_{}", id());
        self.connect()?.query(
            "INSERT INTO user_folders(id,project_id,name,description,color,sort_order)
            VALUES(?,?,?,?,?,(SELECT count(*) FROM user_folders WHERE project_id=?))",
            &[
                Text(&group),
                Text(project),
                Text(name),
                Text(description),
                Text(color),
                Text(project),
            ],
        )?;
        Ok(json!({"success":true,"folder_id":group,"name":name}))
    }

    pub fn update_assets(&self, project: &str, update: CatalogUpdate) -> Result<usize> {
        let CatalogUpdate { ids, action, value } = update;
        ensure!(
            (1..=500).contains(&ids.len()),
            "Expected a selection of up to 500 assets"
        );
        let db = self.connect()?;
        let selection = serde_json::to_string(&ids)?;
        let scope = [Text(project), Text(&selection)];
        db.transaction(|| {
            let updated = match action.as_str() {
                "remove" => {
                    db.query("INSERT OR IGNORE INTO library_exclusions(project_id,canonical_path)
                        SELECT project_id,canonical_path FROM files WHERE project_id=?
                        AND file_uuid IN (SELECT value FROM json_each(?))", &scope)?;
                    db.query("DELETE FROM files WHERE project_id=? AND file_uuid IN (SELECT value FROM json_each(?))
                        RETURNING file_uuid", &scope)?.len()
                }
                "favorite" => {
                    let favorite = value.as_bool().context("Expected a favorite flag")?;
                    db.query("UPDATE files SET favorite=? WHERE project_id=? AND file_uuid IN (SELECT value FROM json_each(?))
                        RETURNING file_uuid",
                        &[Integer(i64::from(favorite)),scope[0],scope[1]])?.len()
                }
                "tags" => {
                    let new_tags = ordered_tags(&value)?;
                    let records = json_query(&db, "SELECT json_object('uuid',file_uuid,'tags',json(coalesce(nullif(tags,''),'[]')))
                        FROM files WHERE project_id=? AND file_uuid IN (SELECT value FROM json_each(?))", &scope)?;
                    for row in &records {
                        let mut tags: Vec<String> = serde_json::from_value(row["tags"].clone())?;
                        for tag in &new_tags {
                            if !tags.contains(tag) { tags.push(tag.clone()) }
                        }
                        db.query("UPDATE files SET tags=? WHERE project_id=? AND file_uuid=?",
                            &[Text(&serde_json::to_string(&tags)?),Text(project),
                              Text(row["uuid"].as_str().context("Invalid asset UUID")?)])?;
                    }
                    records.len()
                }
                "metadata" => {
                    ensure!(ids.len()==1,"Select one asset to edit metadata");
                    let title = value["title"].as_str().filter(|text|text.chars().count()<=255).context("Invalid title")?;
                    let description = value["description"].as_str().filter(|text|text.chars().count()<=4096).context("Invalid description")?;
                    let tags = if value["tags"].is_null() { None } else {
                        Some(serde_json::to_string(&ordered_tags(&value["tags"])?)?)
                    };
                    db.query("UPDATE files SET user_title=?,user_description=?,tags=coalesce(?,tags)
                        WHERE project_id=? AND file_uuid=? RETURNING file_uuid",
                        &[Text(title),Text(description),tags.as_deref().map_or(Null,Text),Text(project),Text(&ids[0])])?.len()
                }
                "group" | "ungroup" => {
                    let group = value.as_str().context("Invalid group ID")?;
                    ensure!(!db.query("SELECT id FROM user_folders WHERE id=? AND project_id=?",
                        &[Text(group),Text(project)])?.is_empty(),"Unknown group");
                    let sql = if action == "group" {
                        "INSERT OR IGNORE INTO library_group_files(folder_id,file_id) SELECT ?,id FROM files
                          WHERE project_id=? AND file_uuid IN (SELECT value FROM json_each(?)) RETURNING file_id"
                    } else {
                        "DELETE FROM library_group_files WHERE folder_id=? AND file_id IN (
                          SELECT id FROM files WHERE project_id=? AND file_uuid IN (SELECT value FROM json_each(?)))
                          RETURNING file_id"
                    };
                    db.query(sql,&[Text(group),scope[0],scope[1]])?.len()
                }
                _ => anyhow::bail!("Unknown catalog operation"),
            };
            Ok(updated)
        })
    }

    pub fn scan_source(&self, project: &str, source: &str) -> Result<Option<String>> {
        let db = self.connect()?;
        db.transaction(|| {
            let roots = db.query(
                "SELECT path FROM library_sources WHERE project_id=? AND id=?",
                &[Text(project), Text(source)],
            )?;
            let Some(root) = roots.first() else {
                return Ok(None);
            };
            let job = id();
            insert_job(&db, &job, project, Some(source), &[], Some(root))?;
            Ok(Some(job))
        })
    }

    pub fn job(&self, job: &str) -> Result<Option<Value>> {
        let db = self.connect()?;
        let sql = format!(
            "SELECT {JOB_JSON} FROM jobs j LEFT JOIN catalog_imports i ON i.job_id=j.id WHERE j.id=?"
        );
        let Some(mut status) = json_query(&db, &sql, &[Text(job)])?.pop() else {
            return Ok(None);
        };
        if !status["discovered"].is_null() || status["kind"] == "metadata_refresh" {
            status["failed_items"] = json!(json_query(
                &db,
                "SELECT json_object('path',path,'message',message) FROM import_failures WHERE job_id=? ORDER BY path LIMIT 100",
                &[Text(job)]
            )?);
        }
        Ok(Some(status))
    }

    pub fn project_jobs(&self, project: &str) -> Result<Vec<Value>> {
        let db = self.connect()?;
        let sql = format!(
            "SELECT {JOB_JSON} FROM jobs j LEFT JOIN catalog_imports i ON i.job_id=j.id
            WHERE j.project_id=? ORDER BY j.created_at DESC,j.rowid DESC LIMIT 30"
        );
        json_query(&db, &sql, &[Text(project)])
    }

    pub fn active_jobs(&self) -> Result<Vec<Value>> {
        json_query(&self.connect()?,
            "SELECT json_object('id',j.id,'project_id',j.project_id,'kind',j.kind,'state',j.state,
                'processed',j.processed,'library_name',p.name,'discovered',i.discovered,'imported',i.imported,
                'unchanged',i.unchanged,'failures',i.failures,'expected',CASE WHEN i.job_id IS NULL
                    THEN j.total WHEN i.source_id IS NULL THEN json_array_length(i.files_json) END)
             FROM jobs j JOIN projects p ON p.id=j.project_id
             LEFT JOIN catalog_imports i ON i.job_id=j.id
             WHERE j.state IN ('pending','running') ORDER BY j.created_at,j.rowid", &[])
    }

    pub fn cancel(&self, job: &str) -> Result<Option<Value>> {
        self.connect()?.query(
            "UPDATE jobs SET cancel_requested=1,
            stage=CASE WHEN state='pending' THEN 'paused' ELSE stage END,
            state=CASE WHEN state='pending' THEN 'cancelled' ELSE state END
            WHERE id=? AND state IN ('pending','running')",
            &[Text(job)],
        )?;
        self.job(job)
    }

    pub fn resume(&self, job: &str) -> Result<bool> {
        Ok(!self
            .connect()?
            .query(
                "UPDATE jobs SET state='pending',stage='queued',cancel_requested=0,
            error_message=NULL,error_code=NULL WHERE id=? AND kind='catalog_import'
            AND state IN ('cancelled','failed') RETURNING id",
                &[Text(job)],
            )?
            .is_empty())
    }

    pub fn retry(&self, job: &str) -> Result<Option<String>> {
        let db = self.connect()?;
        db.transaction(|| {
            let task = json_query(&db, "SELECT json_object('project',j.project_id,'source',i.source_id,'root',s.path)
                FROM jobs j JOIN catalog_imports i ON i.job_id=j.id
                LEFT JOIN library_sources s ON s.id=i.source_id
                WHERE j.id=? AND j.state='completed' AND EXISTS(SELECT 1 FROM import_failures WHERE job_id=j.id)",
                &[Text(job)])?.pop();
            let Some(task) = task else { return Ok(None) };
            let paths = if task["source"].is_null() {
                db.query("SELECT path FROM import_failures WHERE job_id=? ORDER BY path", &[Text(job)])?
            } else { Vec::new() };
            let paths: Vec<_> = paths.iter().map(String::as_str).collect();
            let next = id();
            insert_job(&db, &next, task["project"].as_str().context("Invalid import project")?,
                task["source"].as_str(), &paths, task["root"].as_str())?;
            Ok(Some(next))
        })
    }

    pub fn index_status(&self, project: &str) -> Result<Value> {
        let db = self.connect()?;
        let mut result = json_query(&db, "SELECT json_object('project_id',p.id,
            'total_files',(SELECT count(*) FROM files WHERE project_id=p.id),
            'keyword',json_object('available',json('true'),'indexed',(
                SELECT count(*) FROM library_search s JOIN files f ON f.id=s.rowid WHERE f.project_id=p.id)))
            FROM projects p WHERE p.id=?", &[Text(project)])?.pop().context("Unknown project")?;
        let mut artifacts = json!({});
        for kind in ["waveform", "audio_vector", "text_vector"] {
            artifacts[kind] = json!({"pending":0,"processing":0,"ready":0,"failed":0,"stale":0});
        }
        for row in json_query(
            &db,
            "SELECT json_object('kind',kind,'state',state,'count',count(*))
            FROM file_artifacts WHERE project_id=? GROUP BY kind,state",
            &[Text(project)],
        )? {
            if let (Some(kind), Some(state)) = (row["kind"].as_str(), row["state"].as_str()) {
                artifacts[kind][state] = row["count"].clone();
            }
        }
        result["artifacts"] = artifacts;
        Ok(result)
    }

    pub fn create_maintenance(&self, project: &str, kind: &str) -> Result<String> {
        ensure!(
            matches!(kind, "metadata_refresh" | "keyword_rebuild"),
            "Invalid maintenance job"
        );
        let job = id();
        self.connect()?.query(
            "INSERT INTO jobs(id,project_id,kind,stage) VALUES (?,?,?,'queued')",
            &[Text(&job), Text(project), Text(kind)],
        )?;
        Ok(job)
    }

    pub fn run_job(&self, job: &str) -> Result<()> {
        let db = self.connect()?;
        let kind = db.query("SELECT kind FROM jobs WHERE id=?", &[Text(job)])?;
        let Some(kind) = kind.first() else {
            return Ok(());
        };
        if kind == "catalog_import" {
            return self.run_import(job);
        }
        let project = db.query(
            "UPDATE jobs SET state='running',stage=?
            WHERE id=? AND state='pending' AND cancel_requested=0 RETURNING project_id",
            &[
                Text(if kind == "keyword_rebuild" {
                    "indexing"
                } else {
                    "probing"
                }),
                Text(job),
            ],
        )?;
        let Some(project) = project.first() else {
            return Ok(());
        };
        let result = match kind.as_str() {
            "keyword_rebuild" => rebuild_keywords(&db, job, project),
            "metadata_refresh" => refresh_metadata(&db, job, project, &self.ucs),
            _ => anyhow::bail!("Unknown background task"),
        };
        if let Err(error) = &result {
            db.query("UPDATE jobs SET state='failed',stage='interrupted',error_code='maintenance_failed',
                error_message=?,updated_at=CURRENT_TIMESTAMP WHERE id=? AND state='running'",
                &[Text(&error.to_string()),Text(job)])?;
        }
        result
    }

    pub fn pending(&self) -> Result<Option<String>> {
        Ok(self
            .connect()?
            .query(
                "SELECT id FROM jobs WHERE kind IN ('catalog_import','keyword_rebuild','metadata_refresh')
            AND state='pending' AND cancel_requested=0 ORDER BY rowid LIMIT 1",
                &[],
            )?
            .pop())
    }

    pub fn run_import(&self, job: &str) -> Result<()> {
        let db = self.connect()?;
        let claim = db.query("UPDATE jobs SET state='running',stage='importing'
            WHERE id=? AND kind='catalog_import' AND state='pending' AND cancel_requested=0 RETURNING project_id",
            &[Text(job)])?;
        let Some(project) = claim.first() else {
            return Ok(());
        };
        let result = self.run_claimed(&db, project, job);
        if let Err(error) = &result {
            db.query("UPDATE jobs SET state='failed',stage='interrupted',error_code='catalog_import_failed',
                error_message=?,updated_at=CURRENT_TIMESTAMP WHERE id=? AND state='running'",
                &[Text(&error.to_string()),Text(job)])?;
        }
        result
    }

    fn run_claimed(&self, db: &Connection, project: &str, job: &str) -> Result<()> {
        let task = json_query(db, "SELECT json_object('source',i.source_id,'discovered',i.discovered,
            'paths',json(i.files_json),'path',s.path,'root',s.canonical_path,'recursive',s.recursive)
            FROM catalog_imports i LEFT JOIN library_sources s ON s.id=i.source_id WHERE i.job_id=?", &[Text(job)])?
            .pop().context("Import job has no catalog record")?;
        let source = task["source"].as_str();
        let root = task["root"].as_str().unwrap_or("");
        let recursive = task["recursive"].as_i64() != Some(0);
        if source.is_some() {
            while is_running(db, job)? {
                let directory = db.query(
                    "SELECT path FROM import_directories WHERE job_id=? ORDER BY id LIMIT 1",
                    &[Text(job)],
                )?;
                let Some(directory) = directory.first() else {
                    break;
                };
                let scanned = match fs::read_dir(directory) {
                    Ok(entries) => import::scan_batches(entries, recursive, |entries| {
                        commit_entries(db, job, project, source, root, entries, &self.ucs)
                    }),
                    Err(error) => Err(error.into()),
                };
                match scanned {
                    Ok(false) => break,
                    Err(error) if error.downcast_ref::<std::io::Error>().is_some() => {
                        let recorded = commit_entries(
                            db,
                            job,
                            project,
                            source,
                            root,
                            vec![Entry::Failure {
                                path: PathBuf::from(directory),
                                message: error.to_string(),
                            }],
                            &self.ucs,
                        )?;
                        if !recorded {
                            break;
                        }
                    }
                    Err(error) => return Err(error),
                    Ok(true) => {}
                }
                db.query("DELETE FROM import_directories WHERE job_id=? AND path=?
                    AND EXISTS (SELECT 1 FROM jobs WHERE id=? AND state='running' AND cancel_requested=0)",
                    &[Text(job),Text(directory),Text(job)])?;
            }
        } else {
            let paths: Vec<String> = serde_json::from_value(task["paths"].clone())?;
            let offset = task["discovered"].as_u64().unwrap_or(0).try_into()?;
            for paths in paths
                .get(offset..)
                .context("Invalid import checkpoint")?
                .chunks(ENTRY_BATCH)
            {
                if !is_running(db, job)? {
                    break;
                }
                let entries = paths
                    .iter()
                    .map(|path| {
                        match fs::metadata(path).and_then(|stat| {
                            if !stat.is_file() {
                                return Err(std::io::Error::other("Expected a regular file"));
                            }
                            Ok((stat.len(), import::unix_nanoseconds(stat.modified()?)))
                        }) {
                            Ok((size, modified_ns)) => Entry::File {
                                path: PathBuf::from(path),
                                size,
                                modified_ns,
                            },
                            Err(error) => Entry::Failure {
                                path: PathBuf::from(path),
                                message: error.to_string(),
                            },
                        }
                    })
                    .collect();
                if !commit_entries(db, job, project, None, root, entries, &self.ucs)? {
                    break;
                }
            }
        }
        db.transaction(|| {
            if !is_running(db, job)? {
                db.query("UPDATE jobs SET state='cancelled',stage='paused' WHERE id=? AND state='running'", &[Text(job)])?;
            } else {
                if let Some(source) = source {
                    let prefix = format!("{}/", root.trim_end_matches('/'));
                    let upper = format!("{}0", root.trim_end_matches('/'));
                    db.query("UPDATE files SET missing=1 WHERE id IN (
                        SELECT file_id FROM source_files WHERE source_id=? AND scan_id<>?)
                        AND canonical_path>=? AND canonical_path<? AND (? OR instr(substr(canonical_path,?),'/')=0)
                        AND EXISTS (SELECT 1 FROM catalog_imports WHERE job_id=? AND incomplete=0)",
                        &[Text(source),Text(job),Text(&prefix),Text(&upper),Integer(i64::from(recursive)),
                          Integer(prefix.chars().count() as i64+1),Text(job)])?;
                }
                db.query("UPDATE jobs SET state='completed',stage=CASE WHEN EXISTS (
                    SELECT 1 FROM catalog_imports WHERE job_id=? AND (incomplete OR failures>0))
                    THEN 'partial' ELSE 'done' END,updated_at=CURRENT_TIMESTAMP WHERE id=?", &[Text(job),Text(job)])?;
            }
            Ok(())
        })
    }
}

fn ordered_tags(value: &Value) -> Result<Vec<String>> {
    let tags: Vec<String> = serde_json::from_value(value.clone())?;
    ensure!(
        tags.len() <= 100
            && tags
                .iter()
                .all(|tag| !tag.is_empty() && tag.chars().count() <= 200),
        "Invalid asset tags"
    );
    let mut seen = std::collections::HashSet::new();
    Ok(tags
        .into_iter()
        .filter(|tag| seen.insert(tag.clone()))
        .collect())
}

fn schema_version(db: &Connection) -> Result<Option<i64>> {
    if db
        .query(
            "SELECT name FROM sqlite_schema WHERE type='table' AND name='schema_meta'",
            &[],
        )?
        .is_empty()
    {
        return Ok(None);
    }
    db.query(
        "SELECT value FROM schema_meta WHERE key='schema_version'",
        &[],
    )?
    .pop()
    .map(|version| version.parse().map_err(Into::into))
    .transpose()
}

fn verify_snapshot(path: &Path, version: i64) -> Result<()> {
    let db = Connection::open(path)?;
    ensure!(
        library_version(&db)? == Some(version) && db.query("PRAGMA quick_check", &[])? == ["ok"],
        "Invalid pre-migration SQLite backup"
    );
    Ok(())
}

fn library_version(db: &Connection) -> Result<Option<i64>> {
    if let Some(version) = schema_version(db)? {
        return Ok(Some(version));
    }
    let tables = db.query("SELECT name FROM sqlite_schema WHERE type='table'", &[])?;
    if tables.is_empty() {
        return Ok(None);
    }
    ensure!(
        tables.iter().any(|table| table == "files")
            && db.query(
                "SELECT name FROM pragma_table_info('files') WHERE name='path'",
                &[]
            )? == ["path"],
        "This database does not match an early SoundBot catalog"
    );
    Ok(Some(0))
}

fn id() -> String {
    Uuid::new_v4().simple().to_string()
}

fn insert_job(
    db: &Connection,
    job: &str,
    project: &str,
    source: Option<&str>,
    paths: &[&str],
    root: Option<&str>,
) -> Result<()> {
    db.query(
        "INSERT INTO jobs(id,project_id,kind,stage) VALUES (?,?,'catalog_import','queued')",
        &[Text(job), Text(project)],
    )?;
    db.query(
        "INSERT INTO catalog_imports(job_id,source_id,files_json) VALUES (?,?,?)",
        &[
            Text(job),
            source.map_or(Null, Text),
            Text(&serde_json::to_string(paths)?),
        ],
    )?;
    if let Some(root) = root {
        db.query(
            "INSERT INTO import_directories(job_id,path) VALUES (?,?)",
            &[Text(job), Text(root)],
        )?;
    }
    Ok(())
}

fn is_running(db: &Connection, job: &str) -> Result<bool> {
    Ok(!db
        .query(
            "SELECT 'yes' FROM jobs WHERE id=? AND state='running' AND cancel_requested=0",
            &[Text(job)],
        )?
        .is_empty())
}

pub fn json_query(db: &Connection, sql: &str, params: &[Parameter<'_>]) -> Result<Vec<Value>> {
    db.query_map(sql, params, |row| Ok(serde_json::from_str(&row.text(0)?)?))
}

fn unicode_path(path: &Path) -> Result<&str> {
    path.to_str().context("Path is not valid Unicode")
}

fn canonical_file(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "An absolute path is required");
    Ok(path.canonicalize()?)
}

pub fn display_path(path: &Path) -> Result<String> {
    let path = unicode_path(path)?;
    #[cfg(windows)]
    {
        if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
            return Ok(format!(r"\\{unc}"));
        }
        if let Some(drive) = path.strip_prefix(r"\\?\") {
            return Ok(drive.to_owned());
        }
    }
    Ok(path.to_owned())
}

pub fn path_key(physical: &Path) -> Result<String> {
    let path = display_path(physical)?;
    #[cfg(windows)]
    return Ok(path.to_lowercase().replace('\\', "/"));
    #[cfg(not(windows))]
    Ok(path)
}

fn candidate(path: &Path, size: u64, modified_ns: i128) -> Result<Candidate> {
    let physical = canonical_file(path)?;
    ensure!(physical.is_file(), "Expected a regular file");
    Ok(Candidate {
        path: display_path(path)?,
        canonical: path_key(&physical)?,
        size: size.try_into()?,
        modified: modified_ns.try_into()?,
    })
}

fn fingerprint(file: &Candidate) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!("{}:{}", file.size, file.modified))
    )
}

fn prior(
    db: &Connection,
    source: Option<&str>,
    project: &str,
    file: &Candidate,
) -> Result<Option<Value>> {
    Ok(json_query(
        db,
        "SELECT json_object('id',f.id,'uuid',f.file_uuid,'size',f.file_size,'mtime',f.mtime_ns,
        'error',f.probe_error,'fingerprint',f.source_fingerprint,'scan',s.scan_id)
        FROM files f LEFT JOIN source_files s ON s.file_id=f.id AND s.source_id=?
        WHERE f.project_id=? AND f.canonical_path=?",
        &[
            source.map_or(Null, Text),
            Text(project),
            Text(&file.canonical),
        ],
    )?
    .pop())
}

fn same_file(file: &Candidate, previous: &Value) -> bool {
    previous["size"].as_i64() == Some(file.size)
        && previous["mtime"].as_i64() == Some(file.modified)
        && previous["error"].is_null()
}

fn excluded(db: &Connection, project: &str, source_root: &str, canonical: &str) -> Result<bool> {
    Ok(!db.query("SELECT 'yes' FROM library_exclusions WHERE project_id=? AND canonical_path=?
        UNION ALL SELECT 'yes' FROM library_excluded_folders WHERE project_id=?
        AND substr(?,1,length(rtrim(canonical_path,'/')||'/'))=rtrim(canonical_path,'/')||'/'
        AND (?=canonical_path OR substr(?,1,length(rtrim(canonical_path,'/')||'/'))<>rtrim(canonical_path,'/')||'/')
        LIMIT 1", &[Text(project),Text(canonical),Text(project),Text(canonical),Text(source_root),Text(source_root)])?.is_empty())
}

fn commit_entries(
    db: &Connection,
    job: &str,
    project: &str,
    source: Option<&str>,
    root: &str,
    entries: Vec<Entry>,
    ucs: &crate::ucs::Workbook,
) -> Result<bool> {
    if !is_running(db, job)? {
        return Ok(false);
    }
    let mut batch = ImportBatch {
        files: Vec::new(),
        failures: Vec::new(),
        directories: Vec::new(),
    };
    let mut seen = std::collections::HashSet::new();
    let mut to_probe: Vec<(usize, PathBuf)> = Vec::new();
    for entry in entries {
        let (path, size, modified_ns) = match entry {
            Entry::Directory { path } => {
                let key = path_key(&canonical_file(&path)?)?;
                // Treat the directory itself as a descendant for exclusion matching.
                if !excluded(
                    db,
                    project,
                    root,
                    &format!("{}/", key.trim_end_matches('/')),
                )? {
                    batch.directories.push(display_path(&path)?);
                }
                continue;
            }
            Entry::Failure { path, message } => {
                batch.failures.push((display_path(&path)?, message));
                continue;
            }
            Entry::File {
                path,
                size,
                modified_ns,
            } => (path, size, modified_ns),
        };
        let file = match candidate(&path, size, modified_ns) {
            Ok(file) => file,
            Err(error) => {
                batch
                    .failures
                    .push((display_path(&path)?, error.to_string()));
                continue;
            }
        };
        if source.is_some()
            && (!seen.insert(file.canonical.clone())
                || excluded(db, project, root, &file.canonical)?)
        {
            continue;
        }
        let old = prior(db, source, project, &file)?;
        if source.is_some() && old.as_ref().and_then(|old| old["scan"].as_str()) == Some(job) {
            continue;
        }
        let unchanged = old.as_ref().is_some_and(|old| same_file(&file, old));
        let fingerprint = fingerprint(&file);
        let slot = batch.files.len();
        batch.files.push(Probed {
            file,
            metadata: None,
            error: String::new(),
            fingerprint,
        });
        if !unchanged {
            to_probe.push((slot, path));
        }
    }
    if !to_probe.is_empty() {
        let probe_results = probe_paths_parallel(&to_probe, ucs);
        for (slot, outcome) in probe_results {
            match outcome {
                Ok(metadata) => batch.files[slot].metadata = Some(metadata),
                Err(failure) => batch.files[slot].error = failure.to_string(),
            }
        }
    }
    db.transaction(|| commit_batch(db, job, project, source, root, batch))
}

fn probe_worker_count(items: usize) -> usize {
    if items <= 1 {
        return 1;
    }
    std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(2)
        .clamp(2, 6)
        .min(items)
}

fn probe_paths_parallel(
    items: &[(usize, PathBuf)],
    ucs: &crate::ucs::Workbook,
) -> Vec<(usize, Result<Value>)> {
    let workers = probe_worker_count(items.len());
    if workers <= 1 {
        return items
            .iter()
            .map(|(slot, path)| (*slot, native_probe(path, ucs)))
            .collect();
    }
    let next = AtomicUsize::new(0);
    let mut results = Vec::with_capacity(items.len());
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut local = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        if index >= items.len() {
                            break;
                        }
                        let (slot, ref path) = items[index];
                        local.push((slot, native_probe(path, ucs)));
                    }
                    local
                })
            })
            .collect();
        for handle in handles {
            if let Ok(chunk) = handle.join() {
                results.extend(chunk);
            }
        }
    });
    results
}

fn native_probe(path: &Path, ucs: &crate::ucs::Workbook) -> Result<Value> {
    let physical = canonical_file(path)?;
    let mut metadata = audio::native_probe(&physical)?;
    if let Some(code) = ucs.category(path)
        && ["catid", "cat_id", "ucs"]
            .iter()
            .all(|key| metadata["tags"][key].as_str().is_none_or(str::is_empty))
    {
        metadata["tags"]["ucs"] = json!(code);
    }
    Ok(metadata)
}

fn commit_batch(
    db: &Connection,
    job: &str,
    project: &str,
    source: Option<&str>,
    root: &str,
    batch: ImportBatch,
) -> Result<bool> {
    if !is_running(db, job)? {
        return Ok(false);
    }
    let mut failures = 0;
    let mut processed = 0;
    let mut unchanged = 0;
    let mut imported = 0;
    for (path, message) in &batch.failures {
        if record_failure(db, job, path, message)? || source.is_none() {
            failures += 1;
            processed += 1;
        }
    }
    if source.is_some() && !batch.failures.is_empty() {
        db.query(
            "UPDATE catalog_imports SET incomplete=1 WHERE job_id=?",
            &[Text(job)],
        )?;
    }
    for path in &batch.directories {
        db.query(
            "INSERT OR IGNORE INTO import_directories(job_id,path) VALUES (?,?)",
            &[Text(job), Text(path)],
        )?;
    }
    for probe in &batch.files {
        let file = &probe.file;
        let old = prior(db, source, project, file)?;
        if source.is_some()
            && (excluded(db, project, root, &file.canonical)?
                || old.as_ref().and_then(|old| old["scan"].as_str()) == Some(job))
        {
            continue;
        }
        let row = if let Some(previous) = old.as_ref().filter(|previous| same_file(file, previous))
        {
            unchanged += 1;
            previous["id"].as_i64().context("Invalid asset row ID")?
        } else {
            ensure!(
                probe.metadata.is_some() || !probe.error.is_empty(),
                "The source changed during the import"
            );
            imported += 1;
            if !probe.error.is_empty() {
                record_failure(db, job, &file.path, &probe.error)?;
                failures += 1;
            } else {
                db.query(
                    "DELETE FROM import_failures WHERE job_id=? AND path=?",
                    &[Text(job), Text(&file.path)],
                )?;
            }
            save_asset(db, project, probe, source.is_none())?
        };
        if let Some(source) = source {
            db.query(
                "INSERT INTO source_files(source_id,file_id,scan_id) VALUES (?,?,?)
                ON CONFLICT(source_id,file_id) DO UPDATE SET scan_id=excluded.scan_id",
                &[Text(source), Integer(row), Text(job)],
            )?;
        } else {
            db.query(
                "DELETE FROM library_exclusions WHERE project_id=? AND canonical_path=?",
                &[Text(project), Text(&file.canonical)],
            )?;
            db.query(
                "UPDATE files SET imported_individually=1 WHERE id=? AND imported_individually=0",
                &[Integer(row)],
            )?;
        }
        db.query(
            "UPDATE files SET missing=0 WHERE id=? AND missing=1",
            &[Integer(row)],
        )?;
        processed += 1;
    }
    db.query(
        "UPDATE catalog_imports SET discovered=discovered+?,imported=imported+?,
        unchanged=unchanged+?,failures=failures+? WHERE job_id=?",
        &[
            Integer(processed),
            Integer(imported),
            Integer(unchanged),
            Integer(failures),
            Text(job),
        ],
    )?;
    db.query("UPDATE jobs SET total=total+?,processed=processed+?,updated_at=CURRENT_TIMESTAMP WHERE id=?",
        &[Integer(processed),Integer(processed),Text(job)])?;
    Ok(true)
}

fn record_failure(db: &Connection, job: &str, path: &str, message: &str) -> Result<bool> {
    let inserted = !db
        .query(
            "INSERT INTO import_failures(job_id,path,message) VALUES (?,?,?)
        ON CONFLICT(job_id,path) DO NOTHING RETURNING path",
            &[Text(job), Text(path), Text(message)],
        )?
        .is_empty();
    if !inserted {
        db.query(
            "UPDATE import_failures SET message=? WHERE job_id=? AND path=?",
            &[Text(message), Text(job), Text(path)],
        )?;
    }
    Ok(inserted)
}

fn save_asset(db: &Connection, project: &str, probe: &Probed, explicit: bool) -> Result<i64> {
    let file = &probe.file;
    let null = Value::Null;
    let metadata = probe.metadata.as_ref().unwrap_or(&null);
    let tags = &metadata["tags"];
    let tag = |keys: &[&str]| {
        keys.iter()
            .filter_map(|key| tags[key].as_str())
            .find(|value| !value.is_empty())
            .unwrap_or("")
            .chars()
            .take(4096)
            .collect::<String>()
    };
    let path = Path::new(&file.path);
    let filename = path
        .file_name()
        .and_then(|part| part.to_str())
        .context("Invalid filename")?;
    let extension = path
        .extension()
        .and_then(|part| part.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let id = id();
    let row = db.query("INSERT INTO files(file_uuid,project_id,path,canonical_path,filename,file_size,mtime_ns,
        source_fingerprint,duration,sample_rate,channels,format,title,description,keywords,library_name,ucs,probe_error,
        imported_individually) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
        ON CONFLICT(project_id,canonical_path) DO UPDATE SET path=excluded.path,filename=excluded.filename,
        file_size=excluded.file_size,mtime_ns=excluded.mtime_ns,source_fingerprint=excluded.source_fingerprint,
        duration=excluded.duration,sample_rate=excluded.sample_rate,channels=excluded.channels,format=excluded.format,
        title=excluded.title,description=excluded.description,keywords=excluded.keywords,library_name=excluded.library_name,
        ucs=excluded.ucs,probe_error=excluded.probe_error,missing=0,updated_at=CURRENT_TIMESTAMP,
        peaks_json=CASE WHEN files.source_fingerprint=excluded.source_fingerprint THEN files.peaks_json END,
        waveform_fingerprint=CASE WHEN files.source_fingerprint=excluded.source_fingerprint THEN files.waveform_fingerprint END
        RETURNING id",
        &[Text(&id),Text(project),Text(&file.path),Text(&file.canonical),Text(filename),Integer(file.size),Integer(file.modified),
        Text(&probe.fingerprint),Real(metadata["duration"].as_f64().unwrap_or(0.0)),
        Integer(metadata["sample_rate"].as_i64().unwrap_or(0)),Integer(metadata["channels"].as_i64().unwrap_or(0)),
        Text(&extension),Text(&tag(&["title"])),Text(&tag(&["description","comment"])),
        Text(&tag(&["keywords","keyword"])),Text(&tag(&["library","library_name"])),Text(&tag(&["catid","cat_id","ucs"])),
        if probe.error.is_empty(){Null}else{Text(&probe.error)},Integer(i64::from(explicit))])?;
    let row_id = row[0].parse()?;
    db.query(
        "UPDATE file_artifacts SET state='stale',source_fingerprint=?
        WHERE file_uuid=(SELECT file_uuid FROM files WHERE id=?) AND source_fingerprint IS NOT ?",
        &[
            Text(&probe.fingerprint),
            Integer(row_id),
            Text(&probe.fingerprint),
        ],
    )?;
    Ok(row_id)
}

fn rebuild_keywords(db: &Connection, job: &str, project: &str) -> Result<()> {
    db.transaction(|| {
        if is_running(db, job)? {
            db.query("DELETE FROM library_search WHERE rowid IN (
                SELECT id FROM files WHERE project_id=?)", &[Text(project)])?;
            db.query("INSERT INTO library_search(rowid,name,description,keywords,tags,ucs,library,path)
                SELECT id,soundbot_terms(filename || ' ' || COALESCE(user_title,title)),
                    soundbot_terms(COALESCE(user_description,description)),soundbot_terms(keywords),
                    soundbot_terms(tags),soundbot_terms(ucs),soundbot_terms(library_name),soundbot_terms(path)
                FROM files WHERE project_id=?", &[Text(project)])?;
        }
        finish_maintenance(db,job,false)
    })
}

fn refresh_metadata(
    db: &Connection,
    job: &str,
    project: &str,
    ucs: &crate::ucs::Workbook,
) -> Result<()> {
    let scope = json_query(
        db,
        "SELECT json_object('total',count(*),'high',coalesce(max(id),0))
        FROM files WHERE project_id=?",
        &[Text(project)],
    )?
    .pop()
    .context("No metadata refresh scope")?;
    let total = scope["total"].as_i64().context("Invalid asset count")?;
    let high = scope["high"].as_i64().context("Invalid asset bound")?;
    db.query(
        "UPDATE jobs SET total=? WHERE id=?",
        &[Integer(total), Text(job)],
    )?;
    let mut last = 0;
    let mut failed = false;
    while is_running(db, job)? {
        let rows = json_query(
            db,
            "SELECT json_object('row',id,'uuid',file_uuid,'path',path,'identity',canonical_path)
            FROM files WHERE project_id=? AND id>? AND id<=? ORDER BY id LIMIT ?",
            &[
                Text(project),
                Integer(last),
                Integer(high),
                Integer(ENTRY_BATCH as i64),
            ],
        )?;
        let Some(end) = rows.last() else { break };
        last = end["row"]
            .as_i64()
            .context("Invalid metadata refresh checkpoint")?;
        let refresh_one = |row: &Value| -> Result<Probed> {
            let path = Path::new(row["path"].as_str().context("Invalid asset path")?);
            let stat = fs::metadata(path)?;
            let file = candidate(path, stat.len(), import::unix_nanoseconds(stat.modified()?))?;
            ensure!(
                row["identity"].as_str() == Some(&file.canonical),
                "Asset moved, please relink it before refreshing"
            );
            let metadata = native_probe(path, ucs)?;
            let fingerprint = fingerprint(&file);
            Ok(Probed {
                file,
                metadata: Some(metadata),
                fingerprint,
                error: String::new(),
            })
        };
        let workers = probe_worker_count(rows.len());
        let updates: Vec<Result<Probed>> = if workers <= 1 {
            rows.iter().map(refresh_one).collect()
        } else {
            let next = AtomicUsize::new(0);
            let mut indexed: Vec<(usize, Result<Probed>)> = Vec::with_capacity(rows.len());
            std::thread::scope(|scope| {
                let handles: Vec<_> = (0..workers)
                    .map(|_| {
                        scope.spawn(|| {
                            let mut local = Vec::new();
                            loop {
                                let index = next.fetch_add(1, Ordering::Relaxed);
                                if index >= rows.len() {
                                    break;
                                }
                                local.push((index, refresh_one(&rows[index])));
                            }
                            local
                        })
                    })
                    .collect();
                for handle in handles {
                    if let Ok(chunk) = handle.join() {
                        indexed.extend(chunk);
                    }
                }
            });
            indexed.sort_unstable_by_key(|(index, _)| *index);
            indexed.into_iter().map(|(_, item)| item).collect()
        };
        db.transaction(|| {
            if !is_running(db, job)? {
                return Ok(());
            }
            for (row, update) in rows.iter().zip(updates) {
                let uuid = row["uuid"].as_str().context("Invalid asset UUID")?;
                let path = row["path"].as_str().context("Invalid asset path")?;
                if db
                    .query(
                        "SELECT 'yes' FROM files WHERE project_id=? AND file_uuid=? AND path=?",
                        &[Text(project), Text(uuid), Text(path)],
                    )?
                    .is_empty()
                {
                    continue;
                }
                match update {
                    Ok(probe) => {
                        save_asset(db, project, &probe, false)?;
                    }
                    Err(error) => {
                        failed = true;
                        record_failure(db, job, path, &error.to_string())?;
                    }
                }
            }
            db.query(
                "UPDATE jobs SET processed=processed+?,updated_at=CURRENT_TIMESTAMP WHERE id=?",
                &[Integer(rows.len() as i64), Text(job)],
            )?;
            Ok(())
        })?;
    }
    db.transaction(|| finish_maintenance(db, job, failed))
}

fn finish_maintenance(db: &Connection, job: &str, failed: bool) -> Result<()> {
    db.query(
        "UPDATE jobs SET state=CASE WHEN cancel_requested THEN 'cancelled' ELSE 'completed' END,
        stage=CASE WHEN cancel_requested THEN 'paused' WHEN ? THEN 'partial' ELSE 'done' END,
        updated_at=CURRENT_TIMESTAMP WHERE id=? AND state='running'",
        &[Integer(i64::from(failed)), Text(job)],
    )?;
    Ok(())
}
