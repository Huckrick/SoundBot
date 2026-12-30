// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::{Read, Seek, SeekFrom, Write};
use std::time::{Duration, Instant};

use futures_util::stream;
use http_body_util::{BodyExt, StreamBody};
use hyper::{
    Response,
    body::{Bytes, Frame},
    header::RANGE,
};

use super::*;
use crate::native_render::{
    automation_excerpt, automation_mix, fingerprint, stage_publish, stage_publish_ext,
};
use crate::sqlite::Parameter;

const MAX_PREVIEW_BYTES: usize = 6 * 1024 * 1024;
const CACHE_BYTES: u64 = 512 * 1024 * 1024;
const CACHE_AGE: f64 = 24.0 * 3600.0;

struct Artifact<'a> {
    workflow: &'a str,
    key: &'a str,
    kind: &'a str,
    sources: &'a Value,
}

impl Service {
    pub(super) fn submit(
        &self,
        db: &Connection,
        client: &Client,
        action: &str,
        payload: &Value,
    ) -> Result<Value> {
        let mut assets = HashSet::new();
        let mut result_id = None;
        let kind = match action {
            "previews" => {
                for clip in list(payload, "clips", 3)? {
                    if clip["asset_id"].is_string() == clip["result_id"].is_string() {
                        return Err(invalid());
                    }
                    if clip["asset_id"].is_string() {
                        assets.insert(field(clip, "asset_id", 64)?);
                    } else {
                        result_id = Some(hex_field(clip, "result_id")?);
                    }
                    number(clip, "start", 0.0, 0.0, 86_400.0)?;
                    number(clip, "duration", 6.0, f64::EPSILON, 30.0)?;
                }
                "automation_preview"
            }
            "renders" => {
                let mut size = 0;
                validate_effects(payload.get("master_effects"))?;
                if payload
                    .get("include_tail")
                    .is_some_and(|value| !value.is_boolean())
                {
                    return Err(invalid());
                }
                for track in list(payload, "tracks", 32)? {
                    validate_effects(track.get("effects"))?;
                    for clip in list(track, "clips", 128)? {
                        assets.insert(field(clip, "file_id", 64)?);
                        let duration = number(clip, "duration", 0.0, f64::EPSILON, 600.0)?;
                        let start = number(clip, "start", 0.0, 0.0, 600.0)?;
                        if duration <= 0.0 || start + duration > 600.0 {
                            return Err(fault(
                                StatusCode::BAD_REQUEST,
                                "render_too_large",
                                "A render is limited to 10 minutes and 256 MiB",
                            ));
                        }
                        validate_effects(clip.get("effects"))?;
                        size += 1;
                    }
                }
                if size > 128 {
                    return Err(invalid());
                }
                "automation_render"
            }
            "exports" => {
                let has_result = payload["result_id"].is_string();
                let has_asset = payload["asset_id"].is_string();
                if has_result == has_asset {
                    return Err(invalid());
                }
                if has_result {
                    result_id = Some(hex_field(payload, "result_id")?);
                } else {
                    field(payload, "asset_id", 64)?;
                }
                if payload["directory_id"].is_string() {
                    hex_field(payload, "directory_id")?;
                } else if payload["output_dir"].is_string() {
                    let raw = field(payload, "output_dir", 32768)?;
                    if !Path::new(raw).is_absolute() {
                        return Err(invalid());
                    }
                }
                "automation_export"
            }
            _ => return Err(invalid()),
        };
        let requested_library = if payload["library_id"].is_null() {
            None
        } else {
            Some(field(payload, "library_id", 128)?)
        };
        let data = payload.to_string();
        let hash = security::digest(serde_json::to_vec(&(kind, payload))?.as_slice());
        let key = if kind == "automation_preview" {
            security::id()
        } else if let Some(explicit) = payload["idempotency_key"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            if explicit.chars().count() > 128 || explicit.contains('\0') {
                return Err(invalid());
            }
            explicit.to_owned()
        } else {
            security::id()
        };
        let job = db.transaction(|| {
            self.client(db, &client.id)?;
            if let Some(previous) = one(db,"SELECT json_object('id',job_id,'hash',request_hash)
                FROM automation_jobs WHERE client_id=? AND request_key=?", &[Text(&client.id),Text(&key)])? {
                if previous["hash"] != hash {
                    return Err(fault(StatusCode::CONFLICT,"idempotency_conflict","This key already identifies another job"));
                }
                return Ok(field(&previous,"id",32)?.to_owned());
            }
            // Reuse the result's budget without probing files on the submission thread.
            // The worker checks source fingerprints and the artifact before decoding.
            let requested_workflow = if !payload["workflow_id"].is_null() {
                Some(hex_field(payload, "workflow_id")?.to_owned())
            } else if let Some(result) = result_id {
                Some(db.query("SELECT workflow_id FROM automation_artifacts WHERE id=? AND client_id=?",
                    &[Text(result),Text(&client.id)])?.pop().ok_or_else(expired)?)
            } else {
                None
            };
            let workflow = if let Some(id) = requested_workflow.as_deref() {
                let workflow_data = self.workflow(db, client, id)?;
                if requested_library.is_some_and(|lib| workflow_data["project_id"] != lib) {
                    return Err(fault(StatusCode::CONFLICT,"workflow_library_mismatch","A workflow belongs to one library"));
                }
                (id.to_owned(), field(&workflow_data, "project_id", 128)?.to_owned())
            } else {
                let project = self.resolve_library(client, requested_library)?;
                let id = self.ensure_workflow(db, client, None, &project, 120.0, &json!({}))?;
                // Only seed new workflows. Never replace an existing candidate's fingerprint.
                if !assets.is_empty() {
                    let ids = serde_json::to_string(&assets)?;
                    let registered = db.query(
                        "INSERT INTO automation_candidates (workflow_id, file_id, fingerprint)
                         SELECT ?, file_uuid, coalesce(source_fingerprint, '') FROM files
                         WHERE project_id=? AND missing=0 AND file_uuid IN (SELECT value FROM json_each(?))
                         RETURNING file_id",
                        &[Text(&id), Text(&project), Text(&ids)],
                    )?;
                    if registered.len() != assets.len() {
                        return Err(asset_unavailable());
                    }
                }
                (id, project)
            };
            if !db.query("SELECT 'full' FROM jobs WHERE kind GLOB 'automation_*' AND state IN ('pending','running') LIMIT 1 OFFSET 17", &[])?.is_empty() {
                return Err(fault(StatusCode::SERVICE_UNAVAILABLE,"automation_busy","The audio task queue is full"));
            }
            let id = security::id();
            db.query("INSERT INTO jobs(id,project_id,kind,stage) VALUES(?,?,?,'queued')",
                &[Text(&id),Text(&workflow.1),Text(kind)])?;
            db.query("INSERT INTO automation_jobs(job_id,client_id,workflow_id,request_key,request_hash,payload)
                VALUES(?,?,?,?,?,?)", &[Text(&id),Text(&client.id),Text(&workflow.0),Text(&key),Text(&hash),Text(&data)])?;
            Ok(id)
        })?;
        self.touch_presence(client, kind, None);
        self.job(db, client, &job)
    }

    pub(super) fn job(&self, db: &Connection, client: &Client, id: &str) -> Result<Value> {
        let mut value = one(db,"SELECT json_object('job_id',j.id,'kind',j.kind,'workflow_id',a.workflow_id,'state',j.state,'stage',j.stage,
            'processed',j.processed,'total',j.total,'result',json(a.result),'error',json(CASE WHEN j.error_code IS NOT NULL
            THEN json_object('code',j.error_code,'message',j.error_message) END)) FROM jobs j
            JOIN automation_jobs a ON a.job_id=j.id WHERE j.id=? AND a.client_id=?", &[Text(id),Text(&client.id)])?
            .ok_or_else(|| fault(StatusCode::NOT_FOUND,"job_not_found","The automation task is unavailable"))?;
        value["usage"] =
            self.workflow(db, client, field(&value, "workflow_id", 32)?)?["usage"].clone();
        Ok(value)
    }

    pub(super) fn cancel(&self, db: &Connection, client: &Client, id: &str) -> Result<Value> {
        self.job(db, client, id)?;
        db.query("UPDATE jobs SET cancel_requested=1,state=CASE WHEN state='pending' THEN 'cancelled' ELSE state END,
            stage=CASE WHEN state='pending' THEN 'cancelled' ELSE stage END,updated_at=CURRENT_TIMESTAMP
            WHERE id=? AND state IN ('pending','running')", &[Text(id)])?;
        self.job(db, client, id)
    }

    pub(super) fn run_queue(&self) -> Result<()> {
        let db = self.library.connect()?;
        loop {
            db.query(
                "UPDATE jobs SET state='cancelled',stage='cancelled',updated_at=CURRENT_TIMESTAMP
                WHERE kind GLOB 'automation_*' AND state='pending' AND cancel_requested=1",
                &[],
            )?;
            let Some(job) = db.query("UPDATE jobs SET state='running',stage='working' WHERE id=(
                SELECT id FROM jobs WHERE kind GLOB 'automation_*' AND state='pending' AND cancel_requested=0 ORDER BY rowid LIMIT 1)
                RETURNING id", &[])?.pop() else { break };
            let work = self.run_job(&db, &job);
            let result = match work {
                Ok(result) => db.transaction(|| {
                    db.query("UPDATE automation_jobs SET result=? WHERE job_id=?", &[Text(&result.to_string()),Text(&job)])?;
                    db.query("UPDATE jobs SET state='completed',stage='done',processed=total,updated_at=CURRENT_TIMESTAMP
                        WHERE id=?", &[Text(&job)])?;
                    Ok(())
                }),
                Err(error) => {
                    let info = error.downcast_ref::<Fault>();
                    let cancelled = db.query("SELECT 'yes' FROM jobs WHERE cancel_requested=1 AND id=?", &[Text(&job)])? == ["yes"]
                        || info.is_some_and(|info| matches!(info.code,"job_cancelled" | "automation_unauthorized"));
                    let state = if cancelled { "cancelled" } else { "failed" };
                    let message = info.map_or("The audio operation failed", |info| info.message);
                    let code = if cancelled { "job_cancelled" } else { info.map_or("audio_processing_failed", |info| info.code) };
                    eprintln!("Automation job {state}: {error:#}");
                    db.query("UPDATE jobs SET state=?,stage=?,error_code=?,error_message=?,updated_at=CURRENT_TIMESTAMP WHERE id=?",
                        &[Text(state),Text(state),Text(code),Text(message),Text(&job)]).map(|_| ())
                }
            };
            result?;
            if let Err(error) = self.prune(&db) {
                eprintln!("Automation cache cleanup: {error:#}");
            }
        }
        Ok(())
    }

    fn run_job(&self, db: &Connection, job: &str) -> Result<Value> {
        let work = one(db,"SELECT json_object('kind',j.kind,'client',a.client_id,'workflow',a.workflow_id,'payload',json(a.payload))
            FROM automation_jobs a JOIN jobs j ON j.id=a.job_id WHERE j.id=?", &[Text(job)])?.ok_or_else(job_cancelled)?;
        let client = self.client(db, field(&work, "client", 32)?)?;
        let workflow = self.workflow(db, &client, field(&work, "workflow", 32)?)?;
        let payload = &work["payload"];
        let check = || self.check_job(db, &client, job);
        check()?;
        match work["kind"].as_str() {
            Some("automation_preview") => self.previews(db, &client, &workflow, payload, check),
            Some("automation_render") => self.render(db, &client, &workflow, job, payload, check),
            Some("automation_export") => self.export(db, &client, &workflow, payload, check),
            _ => Err(invalid()),
        }
    }

    fn check_job(&self, db: &Connection, client: &Client, job: &str) -> Result<()> {
        self.client(db, &client.id)?;
        if db.query(
            "SELECT 'active' FROM jobs WHERE id=? AND state='running' AND cancel_requested=0",
            &[Text(job)],
        )? != ["active"]
        {
            return Err(job_cancelled());
        }
        Ok(())
    }

    fn candidate(
        &self,
        db: &Connection,
        project: &str,
        workflow: &str,
        file: &str,
    ) -> Result<(PathBuf, Value)> {
        let saved = db.query(
            "SELECT fingerprint FROM automation_candidates WHERE workflow_id=? AND file_id=?",
            &[Text(workflow), Text(file)],
        )?;
        let saved = saved.first().ok_or_else(|| {
            fault(
                StatusCode::NOT_FOUND,
                "asset_not_selected",
                "Search or inspect this asset before requesting audio",
            )
        })?;
        let path = self
            .catalog
            .asset_path(project, file)?
            .ok_or_else(asset_unavailable)?;
        let fresh = fingerprint(&path).map_err(|_| asset_unavailable())?;
        if saved.is_empty() {
            db.query("UPDATE automation_candidates SET fingerprint=? WHERE workflow_id=? AND file_id=? AND fingerprint=''",
                &[Text(&fresh),Text(workflow),Text(file)])?;
        } else if saved != &fresh {
            return Err(changed());
        }
        Ok((
            path,
            json!({"library_id":project,"file_id":file,"fingerprint":fresh}),
        ))
    }

    fn validate_sources(&self, client: &Client, sources: &Value) -> Result<()> {
        for source in sources
            .as_array()
            .context("Invalid artifact source record")?
        {
            let project = field(source, "library_id", 128)?;
            self.library(client, project)?;
            let path = self
                .catalog
                .asset_path(project, field(source, "file_id", 64)?)?
                .ok_or_else(changed)?;
            if source["fingerprint"] != fingerprint(&path).map_err(|_| changed())? {
                return Err(changed());
            }
        }
        Ok(())
    }

    fn artifact(&self, db: &Connection, client: Option<&Client>, id: &str) -> Result<Value> {
        let artifact = one(db,"SELECT json_object('id',id,'client_id',client_id,'workflow_id',workflow_id,'path',path,'kind',kind,
            'sources',json(sources),'duration',duration,'rate',rate,'channels',channels,'bits',bits,'cache_key',cache_key)
            FROM automation_artifacts WHERE id=?", &[Text(id)])?.ok_or_else(expired)?;
        if let Some(client) = client {
            if artifact["client_id"] != client.id {
                return Err(expired());
            }
            self.validate_sources(client, &artifact["sources"])?;
        }
        self.cache_path(&artifact)?;
        Ok(artifact)
    }

    fn cache_root(&self) -> PathBuf {
        self.profile.join("cache").join("automation")
    }

    fn cache_path(&self, artifact: &Value) -> Result<PathBuf> {
        let path = PathBuf::from(field(artifact, "path", 32768)?);
        if path.parent() != Some(self.cache_root().as_path())
            || path.extension().is_none_or(|extension| extension != "wav")
            || !path.symlink_metadata().is_ok_and(|info| info.is_file())
        {
            return Err(expired());
        }
        let physical = path.canonicalize().map_err(|_| expired())?;
        let expected = self
            .profile
            .canonicalize()?
            .join("cache")
            .join("automation");
        if physical.parent() != Some(expected.as_path()) {
            return Err(expired());
        }
        Ok(physical)
    }

    fn create_artifact(
        &self,
        db: &Connection,
        client: &Client,
        artifact: Artifact<'_>,
        check: &impl Fn() -> Result<()>,
        writer: impl FnOnce(&mut CheckedWrite<'_>) -> Result<u64>,
    ) -> Result<Value> {
        let Artifact {
            workflow,
            key,
            kind,
            sources,
        } = artifact;
        let directory = self.cache_root();
        fs::create_dir_all(&directory)?;
        let physical = directory.canonicalize()?;
        if physical
            != self
                .profile
                .canonicalize()?
                .join("cache")
                .join("automation")
        {
            return Err(fault(
                StatusCode::CONFLICT,
                "cache_directory_changed",
                "Automation cache directory moved",
            ));
        }
        let id = security::id();
        let stage = physical.join(format!(".{id}.part"));
        let path = directory.join(format!("{id}.wav"));
        let result = (|| {
            let file = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&stage)?;
            let mut output = CheckedWrite {
                file,
                check,
                last: Instant::now(),
            };
            writer(&mut output)?;
            output.file.sync_all()?;
            drop(output);
            let mut wave = crate::wave::Wave::open(&stage)?;
            let (format, chunk) = wave.pcm()?;
            let frames = chunk.size / format.frame_bytes() as u64;
            let duration = frames as f64 / f64::from(format.rate);
            let bits = format.sample.width() * 8;
            let size = fs::metadata(&stage)?.len();
            if size == 0 {
                return Err(expired());
            }
            db.transaction(|| {
                check()?;
                self.validate_sources(client,sources)?;
                db.query("INSERT INTO automation_artifacts(id,client_id,workflow_id,cache_key,path,kind,sources,
                    duration,rate,channels,bits,created_at,accessed_at) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
                    &[Text(&id),Text(&client.id),Text(workflow),Text(key),Text(&display_path(&path)?),Text(kind),
                    Text(&sources.to_string()),Real(duration),Integer(i64::from(format.rate)),Integer(format.channels as i64),
                    Integer(bits as i64),Real(clock()),Real(clock())])?;
                fs::rename(&stage,&path)?;
                Ok(json!({"result_id":id,"duration":duration,"sample_rate":format.rate,
                    "channels":format.channels,"bits":bits,"media_url":format!("/media/{id}")}))
            })
        })();
        if result.is_err() {
            let _ = fs::remove_file(stage);
            let _ = fs::remove_file(path);
        }
        result
    }

    fn previews(
        &self,
        db: &Connection,
        client: &Client,
        workflow: &Value,
        payload: &Value,
        check: impl Fn() -> Result<()>,
    ) -> Result<Value> {
        let project = field(workflow, "project_id", 128)?;
        let id = field(workflow, "id", 32)?;
        let mut previews = Vec::new();
        for clip in list(payload, "clips", 3)? {
            check()?;
            let (path, sources, name) = if let Some(file) = clip["asset_id"].as_str() {
                let (path, source) = self.candidate(db, project, id, file)?;
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("SoundBot audio")
                    .to_owned();
                (path, json!([source]), name)
            } else {
                let artifact = self.artifact(db, Some(client), hex_field(clip, "result_id")?)?;
                let sources = artifact["sources"].clone();
                if sources
                    .as_array()
                    .is_none_or(|items| items.iter().any(|source| source["library_id"] != project))
                {
                    return Err(fault(
                        StatusCode::FORBIDDEN,
                        "workflow_library_mismatch",
                        "Preview a result from the same library",
                    ));
                }
                let name = self.artifact_name(db, &artifact)?;
                (self.cache_path(&artifact)?, sources, name)
            };
            let probe = crate::audio::native_probe(&path)?;
            let rate = probe["sample_rate"]
                .as_u64()
                .context("Missing source rate")?
                .min(48_000) as u32;
            let source_channels = probe["channels"]
                .as_u64()
                .context("Missing source channels")?;
            let channels = source_channels.min(2) as u16;
            let start = number(clip, "start", 0.0, 0.0, 86_400.0)?;
            let duration = number(clip, "duration", 6.0, f64::EPSILON, 30.0)?.min(
                probe["duration"]
                    .as_f64()
                    .context("Missing source duration")?
                    - start,
            );
            if duration <= 0.0 {
                return Err(fault(
                    StatusCode::BAD_REQUEST,
                    "invalid_audio_range",
                    "The requested preview is outside the audio",
                ));
            }
            let key = security::digest(
                serde_json::to_vec(&(
                    "preview-rust-2",
                    &client.id,
                    &sources,
                    &path,
                    fingerprint(&path)?,
                    start,
                    duration,
                    rate,
                    channels,
                ))?
                .as_slice(),
            );
            let cached = db
                .query(
                    "SELECT id FROM automation_artifacts WHERE cache_key=?",
                    &[Text(&key)],
                )?
                .pop();
            let mut preview = if let Some(cached) = cached.as_ref()
                && let Ok(artifact) = self.artifact(db, Some(client), cached)
            {
                db.query(
                    "UPDATE automation_workflows SET cache_hits=cache_hits+1 WHERE id=?",
                    &[Text(id)],
                )?;
                db.query(
                    "UPDATE automation_artifacts SET accessed_at=? WHERE id=?",
                    &[Real(clock()), Text(cached)],
                )?;
                public_artifact(&artifact)
            } else {
                if let Some(cached) = cached {
                    db.query(
                        "DELETE FROM automation_artifacts WHERE id=?",
                        &[Text(&cached)],
                    )?;
                }
                self.create_artifact(
                    db,
                    client,
                    Artifact {
                        workflow: id,
                        key: &key,
                        kind: "preview",
                        sources: &sources,
                    },
                    &check,
                    |output| automation_excerpt(&path, start, duration, rate, channels, output),
                )?
            };
            preview["asset_id"] = clip["asset_id"].clone();
            preview["source_result_id"] = clip["result_id"].clone();
            preview["name"] = json!(name);
            preview["start"] = json!(start);
            preview["source_channels"] = json!(source_channels);
            previews.push(preview);
        }
        Ok(json!({"previews":previews}))
    }

    fn render(
        &self,
        db: &Connection,
        client: &Client,
        workflow: &Value,
        job: &str,
        payload: &Value,
        check: impl Fn() -> Result<()>,
    ) -> Result<Value> {
        let project = field(workflow, "project_id", 128)?;
        let id = field(workflow, "id", 32)?;
        let mut seen = HashSet::new();
        let mut sources = Vec::new();
        for track in list(payload, "tracks", 32)? {
            for clip in list(track, "clips", 128)? {
                let file = field(clip, "file_id", 64)?;
                if seen.insert(file) {
                    sources.push(self.candidate(db, project, id, file)?.1);
                }
            }
        }
        let bits = payload["bits"].as_u64().unwrap_or(24);
        if !matches!(bits, 16 | 24) {
            return Err(invalid());
        }
        let request = json!({"project_id":project,"tracks":payload["tracks"],
            "master_effects":payload.get("master_effects").cloned().unwrap_or_else(|| json!([])),
            "include_tail":payload["include_tail"].as_bool().unwrap_or(false),
            "rate":payload["rate"],"channels":payload["channels"]});
        let mut artifact = self.create_artifact(
            db,
            client,
            Artifact {
                workflow: id,
                key: job,
                kind: "render",
                sources: &json!(sources),
            },
            &check,
            |output| automation_mix(&self.catalog, request, bits as u8, output),
        )?;
        artifact["name"] = json!(payload["name"].as_str().unwrap_or("SoundBot mix"));
        Ok(artifact)
    }

    fn export(
        &self,
        db: &Connection,
        client: &Client,
        workflow: &Value,
        payload: &Value,
        check: impl Fn() -> Result<()>,
    ) -> Result<Value> {
        let project = field(workflow, "project_id", 128)?;
        let (directory, strict_match) =
            if let Some(dir_id) = payload["directory_id"].as_str().filter(|s| !s.is_empty()) {
                let dir = db
                    .query(
                        "SELECT path FROM automation_directories WHERE id=? AND client_id=?",
                        &[Text(dir_id), Text(&client.id)],
                    )?
                    .pop()
                    .ok_or_else(|| {
                        fault(
                            StatusCode::FORBIDDEN,
                            "directory_forbidden",
                            "Choose an authorized output directory",
                        )
                    })?;
                (PathBuf::from(dir), true)
            } else if let Some(out_dir) = payload["output_dir"].as_str().filter(|s| !s.is_empty()) {
                let candidate = PathBuf::from(out_dir);
                if !candidate.is_absolute() {
                    return Err(invalid());
                }
                if candidate
                    .components()
                    .any(|part| part == std::path::Component::ParentDir)
                {
                    return Err(invalid());
                }
                let parent = candidate
                    .ancestors()
                    .find(|path| path.exists())
                    .ok_or_else(invalid)?;
                if self.is_protected_library_dir(db, parent)? {
                    return Err(source_protected());
                }
                fs::create_dir_all(&candidate).map_err(|_| {
                    fault(
                        StatusCode::BAD_REQUEST,
                        "invalid_directory",
                        "Cannot create or access the requested output directory",
                    )
                })?;
                (candidate.canonicalize().unwrap_or(candidate), false)
            } else {
                (self.client_export_dir(db, client)?, true)
            };

        let verify_directory = || -> Result<()> {
            let physical = directory
                .canonicalize()
                .ok()
                .filter(|path| path.is_dir())
                .ok_or_else(|| {
                    fault(
                        StatusCode::CONFLICT,
                        "directory_changed",
                        "Output directory is no longer available",
                    )
                })?;
            if strict_match && display_path(&physical)? != display_path(&directory)? {
                return Err(fault(
                    StatusCode::CONFLICT,
                    "directory_changed",
                    "Authorize this output directory again",
                ));
            }
            // Iron Rule: never allow exports into registered library source directories.
            if self.is_protected_library_dir(db, &physical)? {
                return Err(source_protected());
            }
            Ok(())
        };
        verify_directory()?;

        // Direct non-destructive asset export shortcut (copies source bytes safely without modifying source).
        if let Some(asset_id) = payload["asset_id"].as_str().filter(|s| !s.is_empty()) {
            let item = self
                .catalog
                .item(project, asset_id)?
                .ok_or_else(asset_unavailable)?;
            let source_path = self
                .catalog
                .asset_path(project, asset_id)?
                .ok_or_else(asset_unavailable)?;
            let expected_fp = fingerprint(&source_path).map_err(|_| asset_unavailable())?;
            let ext = source_path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("wav");
            let default_stem = item["filename"].as_str().unwrap_or("SoundBot_asset");
            let name = payload["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(default_stem);
            let final_file = stage_publish_ext(
                &directory,
                name,
                ext,
                |writer| {
                    let mut input = fs::File::open(&source_path)?;
                    let mut chunk = vec![0; 1024 * 1024];
                    loop {
                        check()?;
                        let count = input.read(&mut chunk)?;
                        if count == 0 {
                            break;
                        }
                        writer.write_all(&chunk[..count])?;
                    }
                    Ok(())
                },
                || {
                    check()?;
                    verify_directory()?;
                    if fingerprint(&source_path).map_err(|_| changed())? != expected_fp {
                        return Err(changed());
                    }
                    Ok(())
                },
            )?;
            let export_name = final_file["name"].as_str().unwrap_or(name).to_owned();
            let export_path = final_file["path"].as_str().unwrap_or_default().to_owned();
            self.record_activity(
                client,
                "export_audio",
                format!("已导出「{export_name}」"),
                json!({
                    "library_id": project,
                    "asset_id": asset_id,
                    "export_path": export_path,
                    "name": export_name,
                }),
            );
            return Ok(json!({
                "asset_id": asset_id,
                "duration": item["duration"],
                "sample_rate": item["sample_rate"],
                "channels": item["channels"],
                "path": final_file["path"],
                "name": final_file["name"],
            }));
        }

        let result = hex_field(payload, "result_id")?;
        let artifact = self.artifact(db, Some(client), result)?;
        if artifact["kind"] != "render" || artifact["workflow_id"] != workflow["id"] {
            return Err(fault(
                StatusCode::BAD_REQUEST,
                "invalid_render",
                "Export a completed render from this workflow",
            ));
        }
        let path = self.cache_path(&artifact)?;
        let name = payload["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("SoundBot mix");
        let final_file = stage_publish(
            &directory,
            name,
            |writer| {
                let mut input = fs::File::open(&path)?;
                let mut chunk = vec![0; 1024 * 1024];
                loop {
                    check()?;
                    let count = input.read(&mut chunk)?;
                    if count == 0 {
                        break;
                    }
                    writer.write_all(&chunk[..count])?;
                }
                Ok(())
            },
            || {
                check()?;
                verify_directory()?;
                self.artifact(db, Some(client), result)?;
                Ok(())
            },
        )?;
        let mut public = public_artifact(&artifact);
        public["path"] = final_file["path"].clone();
        public["name"] = final_file["name"].clone();
        let export_name = final_file["name"].as_str().unwrap_or(name).to_owned();
        let export_path = final_file["path"].as_str().unwrap_or_default().to_owned();
        self.record_activity(
            client,
            "export_audio",
            format!("已导出混音「{export_name}」"),
            json!({
                "library_id": project,
                "result_id": result,
                "export_path": export_path,
                "name": export_name,
            }),
        );
        Ok(public)
    }

    pub(super) fn audio_response(
        &self,
        db: &Connection,
        client: &Client,
        workflow: &str,
        id: &str,
    ) -> Reply {
        let prepare = (|| {
            let workflow_data = self.workflow(db, client, workflow)?;
            let artifact = self.artifact(db, Some(client), id)?;
            if artifact["kind"] != "preview" {
                return Err(fault(
                    StatusCode::BAD_REQUEST,
                    "preview_required",
                    "Request a short preview before reading audio",
                ));
            }
            if artifact["sources"].as_array().is_none_or(|items| {
                items
                    .iter()
                    .any(|item| item["library_id"] != workflow_data["project_id"])
            }) {
                return Err(fault(
                    StatusCode::FORBIDDEN,
                    "workflow_library_mismatch",
                    "This preview belongs to another library",
                ));
            }
            let mut data = Vec::new();
            fs::File::open(self.cache_path(&artifact)?)?
                .take((MAX_PREVIEW_BYTES + 1) as u64)
                .read_to_end(&mut data)?;
            if data.len() > MAX_PREVIEW_BYTES || data.len() <= 44 {
                return Err(expired());
            }
            let seconds = artifact["duration"]
                .as_f64()
                .context("Missing preview duration")?;
            db.transaction(|| {
                self.client(db,&client.id)?;
                if db.query("UPDATE automation_workflows SET sent_seconds=sent_seconds+?,preview_count=preview_count+1
                    WHERE id=? AND sent_seconds+?<=budget+0.0001 RETURNING id", &[Real(seconds),Text(workflow),Real(seconds)])?.is_empty() {
                    return Err(fault(StatusCode::CONFLICT,"audio_budget_exceeded","The workflow audio budget is exhausted"));
                }
                db.query("UPDATE automation_artifacts SET accessed_at=? WHERE id=?", &[Real(clock()),Text(id)])?;
                Ok(())
            })?;
            let reservation = Reservation {
                library: self.library.clone(),
                workflow: workflow.to_owned(),
                duration: seconds,
                length: data.len(),
                sent: 0,
            };
            Ok((data, reservation))
        })();
        match prepare {
            Ok((data, reservation)) => {
                let body = stream::unfold(
                    (Bytes::from(data), reservation),
                    |(mut data, mut reservation)| async move {
                        if data.is_empty() {
                            return None;
                        }
                        let frame = data.split_to(data.len().min(65_536));
                        reservation.sent += frame.len();
                        Some((
                            Ok::<_, std::io::Error>(Frame::data(frame)),
                            (data, reservation),
                        ))
                    },
                );
                Response::builder()
                    .header("content-type", "audio/wav")
                    .header("cache-control", "no-store")
                    .body(StreamBody::new(body).boxed_unsync())
                    .expect("static audio headers")
            }
            Err(error) => reply(Err(error), StatusCode::OK),
        }
    }

    pub(super) fn present(
        &self,
        db: &Connection,
        client: &Client,
        payload: &Value,
    ) -> Result<Value> {
        let (workflow_id, project) = if let Some(id) =
            payload["workflow_id"].as_str().filter(|s| !s.is_empty())
        {
            if !security::valid_hex(id, 32) {
                return Err(invalid());
            }
            let workflow = self.workflow(db, client, id)?;
            (Some(id.to_owned()), field(&workflow, "project_id", 128)?.to_owned())
        } else {
            let project = self.resolve_library(client, payload["library_id"].as_str())?;
            (None, project)
        };

        if let Some(file) = payload["asset_id"].as_str().filter(|s| !s.is_empty()) {
            if let Some(wf) = &workflow_id {
                if self.candidate(db, &project, wf, file).is_err()
                    && self.catalog.item(&project, file)?.is_none()
                {
                    return Err(asset_unavailable());
                }
            } else if self.catalog.item(&project, file)?.is_none() {
                return Err(asset_unavailable());
            }
        }
        let mut asset_ids: Vec<String> = Vec::new();
        if let Some(list_val) = payload["asset_ids"].as_array() {
            if list_val.len() > 200 {
                return Err(invalid());
            }
            let mut seen = HashSet::new();
            for item in list_val {
                let id = item
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 64)
                    .ok_or_else(invalid)?;
                if seen.insert(id) && self.catalog.item(&project, id)?.is_some() {
                    asset_ids.push(id.to_owned());
                }
            }
        }
        if let Some(result) = payload["result_id"].as_str().filter(|s| !s.is_empty()) {
            let artifact = self.artifact(db, Some(client), result)?;
            if let Some(wf) = &workflow_id
                && artifact["workflow_id"] != *wf
            {
                return Err(fault(
                    StatusCode::FORBIDDEN,
                    "workflow_library_mismatch",
                    "Choose an artifact from the workflow",
                ));
            }
        }

        let resolved_folder =
            self.resolve_folder(db, &project, payload["folder"].as_str(), false)?;
        let query_override = if payload["query"].is_string()
            || resolved_folder.is_some()
            || payload["tag"].is_string()
            || payload["group"].is_string()
        {
            Some(json!({
                "query": payload["query"].as_str().unwrap_or_default(),
                "folder": resolved_folder,
                "tag": payload["tag"].as_str(),
                "group": payload["group"].as_str(),
            }))
        } else {
            None
        };
        let autoplay = payload["autoplay"].as_bool().unwrap_or(false);
        let note = payload["note"]
            .as_str()
            .map(|s| s.trim().chars().take(240).collect::<String>())
            .filter(|s| !s.is_empty());

        let presentation = security::id();
        let summary = if let Some(text) = &note {
            text.clone()
        } else if !asset_ids.is_empty() {
            format!("推送 {} 个精选素材到主界面", asset_ids.len())
        } else if payload["result_id"].is_string() {
            "推送渲染结果到主界面".to_owned()
        } else if payload["asset_id"].is_string() {
            "定位并展示选中素材".to_owned()
        } else {
            "同步检索视图到主界面".to_owned()
        };
        let seq = self.record_activity(
            client,
            "show_in_soundbot",
            summary,
            json!({
                "presentation_id": presentation,
                "library_id": project,
                "asset_ids": asset_ids,
                "asset_id": payload["asset_id"],
                "result_id": payload["result_id"],
            }),
        );
        let entry = json!({
            "id": presentation,
            "seq": seq,
            "client_name": client.name,
            "library_id": project,
            "workflow_id": workflow_id,
            "asset_id": payload["asset_id"],
            "asset_ids": asset_ids,
            "result_id": payload["result_id"],
            "query_override": query_override,
            "autoplay": autoplay,
            "note": note,
        });
        let mut queue = self
            .presentations
            .lock()
            .map_err(|_| anyhow::anyhow!("Presentation queue unavailable"))?;
        if queue.len() == 32 {
            queue.pop_front();
        }
        queue.push_back(entry);
        let auto_stage = self.workspace_snapshot().auto_stage;
        Ok(json!({
            "presentation_id": presentation,
            "status": "available_in_soundbot",
            "auto_stage": auto_stage,
            "staged_count": asset_ids.len(),
        }))
    }

    pub(super) fn presentation_list(&self) -> Result<Value> {
        let queue = self
            .presentations
            .lock()
            .map_err(|_| anyhow::anyhow!("Presentation queue unavailable"))?;
        Ok(json!({"items":*queue}))
    }

    pub(super) fn review_job(&self, db: &Connection, job: &str) -> Result<Value> {
        let data = one(db,"SELECT json_object('workflow_id',a.workflow_id,'result',json(a.result),
            'id',c.id,'name',c.name,'libraries',json(c.libraries)) FROM automation_jobs a
            JOIN jobs j ON j.id=a.job_id JOIN automation_clients c ON c.id=a.client_id
            WHERE a.job_id=? AND j.kind='automation_render' AND j.state='completed' AND c.enabled=1",&[Text(job)])?
            .ok_or_else(expired)?;
        self.present(
            db,
            &client_from(&data)?,
            &json!({"workflow_id":data["workflow_id"],"result_id":data["result"]["result_id"]}),
        )
    }

    pub(super) fn presentation_details(&self, db: &Connection, id: &str) -> Result<Value> {
        let mut presentation = self
            .presentations
            .lock()
            .map_err(|_| anyhow::anyhow!("Presentation queue unavailable"))?
            .iter()
            .find(|item| item["id"] == id)
            .cloned()
            .ok_or_else(|| {
                fault(
                    StatusCode::NOT_FOUND,
                    "presentation_expired",
                    "This presentation is no longer available",
                )
            })?;
        let project = field(&presentation, "library_id", 128)?.to_owned();
        if let Some(override_query) = presentation
            .get("query_override")
            .filter(|v| v.is_object())
            .cloned()
        {
            presentation["query"] = override_query;
        } else if let Some(workflow) = presentation["workflow_id"].as_str() {
            let query = db.query(
                "SELECT query_json FROM automation_workflows WHERE id=?",
                &[Text(workflow)],
            )?;
            presentation["query"] = query
                .first()
                .map(|query| serde_json::from_str(query))
                .transpose()?
                .unwrap_or(json!({}));
        } else {
            presentation["query"] = json!({});
        }
        if let Some(ids) = presentation["asset_ids"].as_array()
            && !ids.is_empty()
        {
            let mut assets = Vec::new();
            for item in ids {
                if let Some(asset_id) = item.as_str()
                    && let Ok(Some(record)) = self.catalog.item(&project, asset_id)
                {
                    assets.push(record);
                }
            }
            presentation["assets"] = json!(assets);
        }
        if let Some(id) = presentation["result_id"].as_str() {
            let artifact = self.artifact(db, None, id)?;
            let name = self.artifact_name(db, &artifact)?;
            let filename = if name.to_ascii_lowercase().ends_with(".wav") {
                name
            } else {
                format!("{name}.wav")
            };
            presentation["audio"] = json!({"path":artifact["path"],"filename":filename,
                "duration":artifact["duration"],"sample_rate":artifact["rate"],"channels":artifact["channels"]});
        }
        Ok(presentation)
    }

    fn artifact_name(&self, db: &Connection, artifact: &Value) -> Result<String> {
        let payload = one(
            db,
            "SELECT payload FROM automation_jobs WHERE job_id=?",
            &[Text(field(artifact, "cache_key", 64)?)],
        )?;
        Ok(payload
            .as_ref()
            .and_then(|value| value["name"].as_str())
            .unwrap_or("SoundBot mix")
            .to_owned())
    }

    pub(super) fn result_waveform(&self, db: &Connection, id: &str) -> Result<Value> {
        crate::native_media::waveform_file(&self.cache_path(&self.artifact(db, None, id)?)?)
    }

    pub(super) fn result_source(&self, db: &Connection, id: &str, headers: &HeaderMap) -> Reply {
        match self
            .artifact(db, None, id)
            .and_then(|artifact| self.cache_path(&artifact))
        {
            Ok(path) => crate::server::asset_source(
                &path,
                headers.get(RANGE).and_then(|entry| entry.to_str().ok()),
                false,
                "audio/wav",
            ),
            Err(error) => reply(Err(error), StatusCode::OK),
        }
    }

    fn prune(&self, db: &Connection) -> Result<()> {
        let rows = json_query(db,"SELECT json_object('id',id,'path',path,'accessed',accessed_at)
            FROM automation_artifacts a WHERE NOT EXISTS (SELECT 1 FROM automation_jobs j
            JOIN jobs row ON row.id=j.job_id WHERE j.workflow_id=a.workflow_id AND row.state IN ('pending','running'))
            ORDER BY accessed_at DESC", &[])?;
        let mut used = 0_u64;
        for row in rows {
            let id = field(&row, "id", 32)?;
            let path = Path::new(field(&row, "path", 32768)?);
            if path.parent() != Some(self.cache_root().as_path()) {
                continue;
            }
            if let Ok(path) = self.cache_path(&row) {
                let size = path.metadata()?.len();
                used = used.saturating_add(size);
                if used <= CACHE_BYTES
                    && clock() - row["accessed"].as_f64().unwrap_or_default() <= CACHE_AGE
                {
                    continue;
                }
                if fs::remove_file(path).is_err() {
                    continue;
                }
            }
            db.query("DELETE FROM automation_artifacts WHERE id=?", &[Text(id)])?;
        }
        Ok(())
    }
}

pub(super) fn source_protected() -> anyhow::Error {
    fault(
        StatusCode::FORBIDDEN,
        "source_protected",
        "Choose a destination outside registered sound library source directories",
    )
}

fn validate_effects(effects: Option<&Value>) -> Result<()> {
    if let Some(effects) = effects {
        let effects = effects.as_array().ok_or_else(invalid)?;
        if effects.len() > 12
            || effects.iter().any(|effect| {
                !matches!(
                    effect["kind"].as_str(),
                    Some("normalize" | "eq" | "compressor" | "reverb")
                )
            })
        {
            return Err(invalid());
        }
    }
    Ok(())
}

fn job_cancelled() -> anyhow::Error {
    fault(
        StatusCode::CONFLICT,
        "job_cancelled",
        "The automation job was cancelled",
    )
}

fn changed() -> anyhow::Error {
    fault(
        StatusCode::CONFLICT,
        "source_changed",
        "The source changed; refresh and render again",
    )
}

fn expired() -> anyhow::Error {
    fault(
        StatusCode::NOT_FOUND,
        "artifact_expired",
        "The audio artifact expired; prepare it again",
    )
}

fn public_artifact(shape: &Value) -> Value {
    json!({"result_id":shape["id"],"duration":shape["duration"],"sample_rate":shape["rate"],
        "channels":shape["channels"],"bits":shape["bits"],"media_url":format!("/media/{}",shape["id"].as_str().unwrap_or_default())})
}

struct CheckedWrite<'a> {
    file: fs::File,
    check: &'a dyn Fn() -> Result<()>,
    last: Instant,
}

impl Write for CheckedWrite<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.last.elapsed() >= Duration::from_millis(150) {
            (self.check)().map_err(std::io::Error::other)?;
            self.last = Instant::now();
        }
        self.file.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

impl Seek for CheckedWrite<'_> {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(position)
    }
}

struct Reservation {
    library: Library,
    workflow: String,
    duration: f64,
    length: usize,
    sent: usize,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let remainder = self.duration * (1.0 - self.sent as f64 / self.length as f64);
        if let Err(error) = self.library.connect().and_then(|db| {
            let args: &[Parameter<'_>] = &[Real(remainder),Integer(self.sent as i64),Real(clock()),Text(&self.workflow)];
            db.query("UPDATE automation_workflows SET sent_seconds=max(0,sent_seconds-?),sent_bytes=sent_bytes+?,
                updated_at=? WHERE id=?",args)?;
            Ok(())
        }) {
            eprintln!("Automation usage reconciliation: {error:#}");
        }
    }
}
