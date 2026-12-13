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
use crate::native_render::{automation_excerpt, automation_mix, fingerprint, stage_publish};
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
        let kind = match action {
            "previews" => {
                for clip in list(payload, "clips", 3)? {
                    if clip["asset_id"].is_string() == clip["result_id"].is_string() {
                        return Err(invalid());
                    }
                    number(clip, "start", 0.0, 0.0, 86_400.0)?;
                    number(clip, "duration", 6.0, f64::EPSILON, 30.0)?;
                }
                "automation_preview"
            }
            "renders" => {
                let mut size = 0;
                for track in list(payload, "tracks", 32)? {
                    reject_foreign_effects(track)?;
                    for clip in list(track, "clips", 128)? {
                        field(clip, "file_id", 64)?;
                        let duration = number(clip, "duration", 0.0, f64::EPSILON, 600.0)?;
                        let start = number(clip, "start", 0.0, 0.0, 600.0)?;
                        if duration <= 0.0 || start + duration > 600.0 {
                            return Err(fault(
                                StatusCode::BAD_REQUEST,
                                "render_too_large",
                                "A render is limited to 10 minutes and 256 MiB",
                            ));
                        }
                        reject_foreign_effects(clip)?;
                        size += 1;
                    }
                }
                if size > 128 {
                    return Err(invalid());
                }
                "automation_render"
            }
            "exports" => {
                hex_field(payload, "result_id")?;
                hex_field(payload, "directory_id")?;
                "automation_export"
            }
            _ => return Err(invalid()),
        };
        let workflow = hex_field(payload, "workflow_id")?;
        let data = payload.to_string();
        let hash = security::digest(serde_json::to_vec(&(kind, payload))?.as_slice());
        let key = if kind == "automation_preview" {
            security::id()
        } else {
            field(payload, "idempotency_key", 128)?.to_owned()
        };
        let job = db.transaction(|| {
            let workflow_data = self.workflow(db, client, workflow)?;
            self.client(db, &client.id)?;
            if let Some(previous) = one(db,"SELECT json_object('id',job_id,'hash',request_hash)
                FROM automation_jobs WHERE client_id=? AND request_key=?", &[Text(&client.id),Text(&key)])? {
                if previous["hash"] != hash {
                    return Err(fault(StatusCode::CONFLICT,"idempotency_conflict","This key already identifies another job"));
                }
                return Ok(field(&previous,"id",32)?.to_owned());
            }
            if !db.query("SELECT 'full' FROM jobs WHERE kind GLOB 'automation_*' AND state IN ('pending','running') LIMIT 1 OFFSET 17", &[])?.is_empty() {
                return Err(fault(StatusCode::SERVICE_UNAVAILABLE,"automation_busy","The audio task queue is full"));
            }
            let id = security::id();
            db.query("INSERT INTO jobs(id,project_id,kind,stage) VALUES(?,?,?,'queued')",
                &[Text(&id),Text(field(&workflow_data,"project_id",128)?),Text(kind)])?;
            db.query("INSERT INTO automation_jobs(job_id,client_id,workflow_id,request_key,request_hash,payload)
                VALUES(?,?,?,?,?,?)", &[Text(&id),Text(&client.id),Text(workflow),Text(&key),Text(&hash),Text(&data)])?;
            Ok(id)
        })?;
        self.job(db, client, &job)
    }

    pub(super) fn job(&self, db: &Connection, client: &Client, id: &str) -> Result<Value> {
        let mut value = one(db,"SELECT json_object('job_id',j.id,'workflow_id',a.workflow_id,'state',j.state,'stage',j.stage,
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
                    "preview-rust-1",
                    &client.id,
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
        let result = hex_field(payload, "result_id")?;
        let artifact = self.artifact(db, Some(client), result)?;
        if artifact["kind"] != "render" || artifact["workflow_id"] != workflow["id"] {
            return Err(fault(
                StatusCode::BAD_REQUEST,
                "invalid_render",
                "Export a completed render from this workflow",
            ));
        }
        let directory = db
            .query(
                "SELECT path FROM automation_directories WHERE id=? AND client_id=?",
                &[Text(hex_field(payload, "directory_id")?), Text(&client.id)],
            )?
            .pop()
            .ok_or_else(|| {
                fault(
                    StatusCode::FORBIDDEN,
                    "directory_forbidden",
                    "Choose an authorized output directory",
                )
            })?;
        let directory = Path::new(&directory);
        let verify_directory = || -> Result<()> {
            let physical = directory
                .canonicalize()
                .ok()
                .filter(|path| path.is_dir())
                .ok_or_else(|| {
                    fault(
                        StatusCode::CONFLICT,
                        "directory_changed",
                        "Authorize this output directory again",
                    )
                })?;
            if display_path(&physical)? != display_path(directory)? {
                return Err(fault(
                    StatusCode::CONFLICT,
                    "directory_changed",
                    "Authorize this output directory again",
                ));
            }
            Ok(())
        };
        verify_directory()?;
        let path = self.cache_path(&artifact)?;
        let name = payload["name"].as_str().unwrap_or("SoundBot mix");
        let final_file = stage_publish(
            directory,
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
        let id = hex_field(payload, "workflow_id")?;
        let workflow = self.workflow(db, client, id)?;
        let project = field(&workflow, "project_id", 128)?;
        if let Some(file) = payload["asset_id"].as_str() {
            self.candidate(db, project, id, file)?;
        }
        if let Some(result) = payload["result_id"].as_str() {
            let artifact = self.artifact(db, Some(client), result)?;
            if artifact["workflow_id"] != id {
                return Err(fault(
                    StatusCode::FORBIDDEN,
                    "workflow_library_mismatch",
                    "Choose an artifact from the workflow",
                ));
            }
        }
        let presentation = security::id();
        let mut queue = self
            .presentations
            .lock()
            .map_err(|_| anyhow::anyhow!("Presentation queue unavailable"))?;
        if queue.len() == 32 {
            queue.pop_front();
        }
        queue.push_back(
            json!({"id":presentation,"client_name":client.name,"library_id":project,
            "workflow_id":id,"asset_id":payload["asset_id"],"result_id":payload["result_id"]}),
        );
        Ok(json!({"presentation_id":presentation,"status":"available_in_soundbot"}))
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
        let workflow = field(&presentation, "workflow_id", 32)?;
        let query = db.query(
            "SELECT query_json FROM automation_workflows WHERE id=?",
            &[Text(workflow)],
        )?;
        presentation["query"] = query
            .first()
            .map(|query| serde_json::from_str(query))
            .transpose()?
            .unwrap_or(json!({}));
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

fn reject_foreign_effects(scope: &Value) -> Result<()> {
    if let Some(effects) = scope.get("effects") {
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
