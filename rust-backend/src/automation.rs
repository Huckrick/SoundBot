// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use hyper::{HeaderMap, Method, StatusCode, Uri, header::AUTHORIZATION};
use serde_json::{Value, json};

use crate::automation_security as security;
use crate::catalog::{Catalog, Search};
use crate::library::{Library, display_path, json_query};
use crate::server::{Reply, error, reply_json};
use crate::sqlite::{Connection, Parameter::*};

mod audio_job;

#[derive(Debug)]
struct Fault {
    status: StatusCode,
    code: &'static str,
    message: &'static str,
}

impl fmt::Display for Fault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message)
    }
}

impl std::error::Error for Fault {}

fn fault(status: StatusCode, code: &'static str, message: &'static str) -> anyhow::Error {
    Fault {
        status,
        code,
        message,
    }
    .into()
}

fn invalid() -> anyhow::Error {
    fault(
        StatusCode::BAD_REQUEST,
        "invalid_request",
        "Invalid automation request",
    )
}

fn denied() -> anyhow::Error {
    fault(
        StatusCode::UNAUTHORIZED,
        "automation_unauthorized",
        "Automation access is disabled or revoked",
    )
}

fn reply(result: Result<Value>, status: StatusCode) -> Reply {
    match result {
        Ok(value) => reply_json(status, value),
        Err(failure) => match failure.downcast_ref::<Fault>() {
            Some(failure) => error(failure.status, failure.code, failure.message),
            None => {
                eprintln!("SoundBot automation: {failure:#}");
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "automation_error",
                    "The audio operation failed",
                )
            }
        },
    }
}

fn clock() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

fn one(db: &Connection, sql: &str, args: &[crate::sqlite::Parameter<'_>]) -> Result<Option<Value>> {
    Ok(json_query(db, sql, args)?.pop())
}

fn field<'a>(value: &'a Value, name: &str, limit: usize) -> Result<&'a str> {
    value[name]
        .as_str()
        .filter(|text| !text.is_empty() && text.chars().count() <= limit && !text.contains('\0'))
        .ok_or_else(invalid)
}

fn hex_field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    field(value, name, 32).and_then(|text| {
        if security::valid_hex(text, 32) {
            Ok(text)
        } else {
            Err(invalid())
        }
    })
}

fn list<'a>(value: &'a Value, name: &str, limit: usize) -> Result<&'a [Value]> {
    value[name]
        .as_array()
        .filter(|values| (1..=limit).contains(&values.len()))
        .map(Vec::as_slice)
        .ok_or_else(invalid)
}

fn number(value: &Value, name: &str, default: f64, low: f64, high: f64) -> Result<f64> {
    if value[name].is_null() {
        return Ok(default);
    }
    value[name]
        .as_f64()
        .filter(|number| (low..=high).contains(number))
        .ok_or_else(invalid)
}

#[derive(Clone)]
pub struct Automation {
    service: Arc<Service>,
    wake: mpsc::SyncSender<()>,
}

struct Service {
    library: Library,
    catalog: Catalog,
    profile: PathBuf,
    instance: String,
    proof: String,
    presentations: Mutex<VecDeque<Value>>,
}

#[derive(Clone)]
struct Client {
    id: String,
    name: String,
    libraries: Vec<String>,
}

impl Automation {
    pub fn start(library: Library) -> Result<Self> {
        let (wake, queued) = mpsc::sync_channel(1);
        let service = Arc::new(Service {
            catalog: Catalog::live(library.database(), library.ucs.clone()),
            profile: library
                .database()
                .parent()
                .and_then(Path::parent)
                .context("Missing application profile")?
                .to_owned(),
            library,
            instance: security::id(),
            proof: security::secret()?,
            presentations: Mutex::default(),
        });
        let runner = service.clone();
        std::thread::Builder::new()
            .name("soundbot-automation".into())
            .spawn(move || {
                while queued.recv().is_ok() {
                    if let Err(error) = runner.run_queue() {
                        eprintln!("Automation queue: {error:#}");
                    }
                }
            })?;
        Ok(Self { service, wake })
    }

    pub fn publish(&self, port: u16) -> Result<()> {
        security::publish(
            &self.service.profile,
            port,
            &self.service.instance,
            &self.service.proof,
        )
    }

    pub fn route(
        &self,
        method: &Method,
        uri: &Uri,
        headers: &HeaderMap,
        desktop: bool,
        payload: Value,
    ) -> Reply {
        let service = &self.service;
        let segments: Vec<_> = uri
            .path()
            .strip_prefix(security::PREFIX)
            .unwrap_or("")
            .split('/')
            .skip(1)
            .collect();
        if method == Method::GET && segments == ["identity"] {
            let challenge = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
                .find_map(|(name, value)| (name == "challenge").then_some(value));
            return reply(challenge.filter(|value| security::valid_hex(value, 64)).ok_or_else(invalid)
                .and_then(|challenge| Ok(json!({"instance_id":service.instance,"proof":security::proof(&service.proof,&challenge)?}))),
                StatusCode::OK);
        }
        let db = match service.library.connect() {
            Ok(db) => db,
            Err(failure) => return reply(Err(failure), StatusCode::OK),
        };
        if segments.first() == Some(&"admin") {
            if !desktop {
                return error(
                    StatusCode::FORBIDDEN,
                    "desktop_required",
                    "Manage access in SoundBot",
                );
            }
            return service.admin(&db, method, &segments[1..], payload, headers);
        }
        if let Some(instance) = headers.get("x-soundbot-instance")
            && instance.as_bytes() != service.instance.as_bytes()
        {
            return error(
                StatusCode::CONFLICT,
                "instance_changed",
                "Reconnect to SoundBot",
            );
        }
        let token = headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .map_or("", |(_, token)| token);
        let client = match service.authenticate(&db, token) {
            Ok(client) => client,
            Err(failure) => return reply(Err(failure), StatusCode::OK),
        };
        if let (&Method::GET, ["media", artifact]) = (method, segments.as_slice()) {
            let workflow = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
                .find_map(|(name, value)| (name == "workflow_id").then_some(value));
            return service.audio_response(
                &db,
                &client,
                workflow.as_deref().unwrap_or_default(),
                artifact,
            );
        }
        let (result, status) = match (method, segments.as_slice()) {
            (&Method::GET, ["context"]) => (service.context(&db, &client), StatusCode::OK),
            (&Method::POST, ["search"]) => (service.search(&db, &client, &payload), StatusCode::OK),
            (&Method::POST, ["assets", "details"]) => {
                (service.inspect(&db, &client, &payload), StatusCode::OK)
            }
            (&Method::POST, [kind @ ("previews" | "renders" | "exports")]) => {
                let result = service.submit(&db, &client, kind, &payload);
                if result.is_ok() {
                    let _ = self.wake.try_send(());
                }
                (result, StatusCode::ACCEPTED)
            }
            (&Method::GET, ["jobs", job]) => (service.job(&db, &client, job), StatusCode::OK),
            (&Method::POST, ["jobs", job, "cancel"]) => {
                (service.cancel(&db, &client, job), StatusCode::OK)
            }
            (&Method::POST, ["presentation"]) => {
                (service.present(&db, &client, &payload), StatusCode::OK)
            }
            _ => {
                return error(
                    StatusCode::NOT_FOUND,
                    "not_found",
                    "Unknown automation endpoint",
                );
            }
        };
        reply(result, status)
    }
}

impl Service {
    fn admin(
        &self,
        db: &Connection,
        method: &Method,
        segments: &[&str],
        payload: Value,
        headers: &HeaderMap,
    ) -> Reply {
        let (result, status) = match (method, segments) {
            (&Method::GET, ["settings"]) => (self.settings(db), StatusCode::OK),
            (&Method::PUT, ["settings"]) => (self.enable(db, &payload), StatusCode::OK),
            (&Method::POST, ["clients"]) => (self.create_client(db, &payload), StatusCode::CREATED),
            (&Method::DELETE, ["clients", id]) => (self.revoke(db, id), StatusCode::OK),
            (&Method::GET, ["presentations"]) => (self.presentation_list(), StatusCode::OK),
            (&Method::GET, ["presentations", id]) => {
                (self.presentation_details(db, id), StatusCode::OK)
            }
            (&Method::POST, ["jobs", job, "presentation"]) => {
                (self.review_job(db, job), StatusCode::OK)
            }
            (&Method::GET, ["results", id, "waveform"]) => {
                (self.result_waveform(db, id), StatusCode::OK)
            }
            (&Method::GET, ["results", id, "source"]) => {
                return self.result_source(db, id, headers);
            }
            _ => {
                return error(
                    StatusCode::NOT_FOUND,
                    "not_found",
                    "Unknown automation administration endpoint",
                );
            }
        };
        reply(result, status)
    }

    fn enabled(&self, db: &Connection) -> Result<bool> {
        Ok(db.query(
            "SELECT value FROM automation_settings WHERE key='enabled'",
            &[],
        )? == ["true"])
    }

    fn settings(&self, db: &Connection) -> Result<Value> {
        let clients = json_query(
            db,
            "SELECT json_object('id',c.id,'name',c.name,'enabled',c.enabled,
            'library_ids',json(c.libraries),'created_at',c.created_at,
            'directories',json((SELECT json_group_array(json_object('id',d.id,'path',d.path))
                FROM automation_directories d WHERE d.client_id=c.id)))
            FROM automation_clients c WHERE c.enabled=1 ORDER BY c.created_at",
            &[],
        )?;
        Ok(json!({"enabled":self.enabled(db)?,"clients":clients}))
    }

    fn enable(&self, db: &Connection, payload: &Value) -> Result<Value> {
        let enabled = payload["enabled"].as_bool().ok_or_else(invalid)?;
        db.transaction(|| {
            db.query("UPDATE automation_settings SET value=? WHERE key='enabled'", &[Text(if enabled {"true"} else {"false"})])?;
            if !enabled {
                db.query("UPDATE jobs SET cancel_requested=1 WHERE kind GLOB 'automation_*' AND state IN ('pending','running')", &[])?;
            }
            Ok(())
        })?;
        self.settings(db)
    }

    fn create_client(&self, db: &Connection, payload: &Value) -> Result<Value> {
        let name = field(payload, "name", 80)?.trim();
        if name.is_empty() {
            return Err(invalid());
        }
        let libraries: HashSet<&str> = list(payload, "library_ids", 100)?
            .iter()
            .map(|item| {
                item.as_str()
                    .filter(|value| !value.is_empty() && value.len() <= 128)
                    .ok_or_else(invalid)
            })
            .collect::<Result<_>>()?;
        for library in &libraries {
            if !self.catalog.project_exists(library)? {
                return Err(fault(
                    StatusCode::NOT_FOUND,
                    "library_unavailable",
                    "Choose existing libraries",
                ));
            }
        }
        let directories: HashSet<PathBuf> = list(payload, "directories", 20)?
            .iter()
            .map(|item| {
                let path = item
                    .as_str()
                    .map(Path::new)
                    .filter(|path| path.is_absolute())
                    .ok_or_else(invalid)?;
                path.canonicalize()
                    .ok()
                    .filter(|path| path.is_dir())
                    .ok_or_else(|| {
                        fault(
                            StatusCode::BAD_REQUEST,
                            "invalid_directory",
                            "Choose an existing output directory",
                        )
                    })
            })
            .collect::<Result<_>>()?;
        let id = security::id();
        let token = security::secret()?;
        let path = security::credential_path(&self.profile, &id)?;
        security::write(&path, &json!({"client_id":id,"token":token}))?;
        let result = db.transaction(|| {
            db.query("INSERT INTO automation_clients(id,name,token_hash,libraries,created_at) VALUES(?,?,?,?,?)",
                &[Text(&id),Text(name),Text(&security::digest(token.as_bytes())),Text(&serde_json::to_string(&libraries)?),Real(clock())])?;
            for directory in &directories {
                db.query("INSERT INTO automation_directories VALUES(?,?,?)", &[Text(&security::id()),Text(&id),Text(&display_path(directory)?)])?;
            }
            db.query("UPDATE automation_settings SET value='true' WHERE key='enabled'", &[])?;
            Ok(json!({"id":id,"name":name}))
        });
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        result
    }

    fn revoke(&self, db: &Connection, id: &str) -> Result<Value> {
        let path = security::credential_path(&self.profile, id).map_err(|_| invalid())?;
        db.transaction(|| {
            if db.query("UPDATE automation_clients SET enabled=0 WHERE id=? RETURNING id", &[Text(id)])?.is_empty() {
                return Err(fault(StatusCode::NOT_FOUND, "client_not_found","This client is unavailable"));
            }
            db.query("UPDATE jobs SET cancel_requested=1 WHERE id IN (
                SELECT job_id FROM automation_jobs WHERE client_id=?) AND state IN ('pending','running')", &[Text(id)])?;
            Ok(())
        })?;
        if let Err(error) = fs::remove_file(path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("Revoked credential could not be removed: {error}");
        }
        Ok(json!({"revoked":true}))
    }

    fn authenticate(&self, db: &Connection, token: &str) -> Result<Client> {
        if !security::valid_hex(token, 64) || !self.enabled(db)? {
            return Err(denied());
        }
        let client = one(
            db,
            "SELECT json_object('id',id,'name',name,'libraries',json(libraries))
            FROM automation_clients WHERE enabled=1 AND token_hash=?",
            &[Text(&security::digest(token.as_bytes()))],
        )?
        .ok_or_else(denied)?;
        client_from(&client)
    }

    fn client(&self, db: &Connection, id: &str) -> Result<Client> {
        if !self.enabled(db)? {
            return Err(denied());
        }
        let client = one(
            db,
            "SELECT json_object('id',id,'name',name,'libraries',json(libraries))
            FROM automation_clients WHERE enabled=1 AND id=?",
            &[Text(id)],
        )?
        .ok_or_else(denied)?;
        client_from(&client)
    }

    fn library(&self, client: &Client, id: &str) -> Result<()> {
        if !client.libraries.iter().any(|candidate| candidate == id) {
            return Err(fault(
                StatusCode::FORBIDDEN,
                "library_forbidden",
                "This library is outside the client's access",
            ));
        }
        if !self.catalog.project_exists(id)? {
            return Err(fault(
                StatusCode::NOT_FOUND,
                "library_unavailable",
                "The authorized library is unavailable",
            ));
        }
        Ok(())
    }

    fn workflow(&self, db: &Connection, client: &Client, id: &str) -> Result<Value> {
        let workflow = one(
            db,
            "SELECT json_object('id',id,'project_id',project_id,'query',json(query_json),
            'usage',json_object('budget',budget,'sent_seconds',sent_seconds,'sent_bytes',sent_bytes,
            'cache_hits',cache_hits,'preview_count',preview_count,'query_count',query_count))
            FROM automation_workflows WHERE id=? AND client_id=?",
            &[Text(id), Text(&client.id)],
        )?
        .ok_or_else(|| {
            fault(
                StatusCode::NOT_FOUND,
                "workflow_not_found",
                "Search the library to start a workflow",
            )
        })?;
        self.library(client, field(&workflow, "project_id", 128)?)?;
        Ok(workflow)
    }

    fn context(&self, db: &Connection, client: &Client) -> Result<Value> {
        let mut libraries = Vec::new();
        for id in &client.libraries {
            if let Some(lib) = self.library.project(id)? {
                libraries.push(json!({"id":id,"name":lib["name"]}));
            }
        }
        let dirs = db.query_map(
            "SELECT id,path FROM automation_directories WHERE client_id=?",
            &[Text(&client.id)],
            |row| {
                let path = row.text(1)?;
                Ok(json!({"id":row.text(0)?,"name":Path::new(&path).file_name()}))
            },
        )?;
        Ok(
            json!({"connected":true,"version":env!("CARGO_PKG_VERSION"),"instance_id":self.instance,"libraries":libraries,
                "output_directories":dirs,"builtin_effect_parameters":crate::mcp::contract()["builtin_effect_parameters"],
                "defaults":{"search_page":20,"preview_seconds":6,"preview_batch":3,"audio_budget_seconds":60,"review_rounds":3,"review_candidates":9},
                "capabilities":{"keyword_search":true,"audio_preview":true,"mix_render":true,
                    "builtin_effects":["eq","compressor","reverb","normalize"],"preview_max_seconds":30,
                    "render_tracks":32,"render_clips":128,"render_max_seconds":600,"render_max_bytes":256*1024*1024}
            }),
        )
    }

    fn search(&self, db: &Connection, client: &Client, payload: &Value) -> Result<Value> {
        let project = field(payload, "library_id", 128)?;
        self.library(client, project)?;
        let mut query = json!({});
        for key in [
            "folder",
            "tag",
            "group",
            "ucs",
            "favorite",
            "audio_format",
            "channels",
            "min_duration",
            "max_duration",
        ] {
            query[key] = payload[key].clone();
        }
        let text = payload["query"].as_str().unwrap_or_default();
        if text.chars().count() > 300 {
            return Err(invalid());
        }
        query["query"] = json!(text);
        let signature = security::digest(serde_json::to_vec(&(project, &query))?.as_slice());
        let cursor = if let Some(raw) = payload["cursor"].as_str() {
            let invalid_cursor = || {
                fault(
                    StatusCode::BAD_REQUEST,
                    "invalid_cursor",
                    "Use the cursor returned for the same query",
                )
            };
            let value: Value = serde_json::from_str(raw).map_err(|_| invalid_cursor())?;
            if raw.len() > 2048
                || value["query"] != signature
                || !value["position"]
                    .as_array()
                    .is_some_and(|parts| parts.len() == 2)
            {
                return Err(invalid_cursor());
            }
            Some(value["position"].to_string())
        } else {
            None
        };
        let limit = payload["limit"].as_i64().unwrap_or(20);
        if !(1..=100).contains(&limit) {
            return Err(invalid());
        }
        let mut filters: Search = serde_json::from_value(query.clone()).map_err(|_| invalid())?;
        filters.q = text.to_owned();
        filters.format = query["audio_format"].as_str().map(str::to_owned);
        filters.limit = Some(limit);
        filters.cursor = cursor;
        filters.include_total = Some(false);
        if let Some(folder) = filters.folder.as_mut()
            && let Ok(physical) = Path::new(folder).canonicalize()
        {
            *folder = crate::library::path_key(&physical)?;
        }
        let page = self.catalog.find(project, &filters)?;
        let files = page["files"]
            .as_array()
            .context("Catalog returned no file list")?;
        let workflow = db.transaction(|| {
            let workflow = if let Some(id) = payload["workflow_id"].as_str() {
                let previous = self.workflow(db, client, id)?;
                if previous["project_id"] != project {
                    return Err(fault(StatusCode::CONFLICT,"workflow_library_mismatch","A workflow belongs to one library"));
                }
                id.to_owned()
            } else {
                let id = security::id();
                let budget = number(payload, "audio_budget_seconds", 60.0, 1.0, 3600.0)?;
                db.query("INSERT INTO automation_workflows(id,client_id,project_id,budget,query_json,created_at,updated_at)
                    VALUES(?,?,?,?,?,?,?)", &[Text(&id),Text(&client.id),Text(project),Real(budget),Text(&query.to_string()),Real(clock()),Real(clock())])?;
                id
            };
            for item in files { save_candidate(db, &workflow, item, true)?; }
            db.query("UPDATE automation_workflows SET query_json=?,query_count=query_count+1,updated_at=? WHERE id=?",
                &[Text(&query.to_string()),Real(clock()),Text(&workflow)])?;
            Ok(workflow)
        })?;
        let next = (!page["next_cursor"].is_null())
            .then(|| json!({"query":signature,"position":page["next_cursor"]}).to_string());
        Ok(json!({"workflow_id":workflow,"library_id":project,
            "files":files.iter().map(|item| public_asset(item,false)).collect::<Vec<_>>(),
            "next_cursor":next,"has_more":next.is_some(),"audio_decoded_seconds":0}))
    }

    fn inspect(&self, db: &Connection, client: &Client, payload: &Value) -> Result<Value> {
        let id = hex_field(payload, "workflow_id")?;
        let workflow = self.workflow(db, client, id)?;
        let project = field(&workflow, "project_id", 128)?;
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for asset in list(payload, "asset_ids", 20)? {
            let asset = asset
                .as_str()
                .filter(|asset| !asset.is_empty() && asset.len() <= 64)
                .ok_or_else(invalid)?;
            if !seen.insert(asset) {
                continue;
            }
            let item = self
                .catalog
                .item(project, asset)?
                .ok_or_else(asset_unavailable)?;
            items.push(item);
        }
        db.transaction(|| {
            for item in &items {
                save_candidate(db, id, item, false)?;
            }
            Ok(())
        })?;
        Ok(
            json!({"workflow_id":id,"files":items.iter().map(|item| public_asset(item,true)).collect::<Vec<_>>()}),
        )
    }
}

fn client_from(value: &Value) -> Result<Client> {
    Ok(Client {
        id: field(value, "id", 32)?.to_owned(),
        name: field(value, "name", 80)?.to_owned(),
        libraries: serde_json::from_value(value["libraries"].clone())?,
    })
}

fn asset_unavailable() -> anyhow::Error {
    fault(
        StatusCode::NOT_FOUND,
        "asset_unavailable",
        "The asset is no longer available in the library",
    )
}

fn save_candidate(db: &Connection, workflow: &str, item: &Value, replace: bool) -> Result<()> {
    let id = field(item, "id", 64)?;
    let fingerprint = item["source_fingerprint"].as_str().unwrap_or_default();
    db.query("INSERT INTO automation_candidates VALUES(?,?,?) ON CONFLICT(workflow_id,file_id)
        DO UPDATE SET fingerprint=CASE WHEN ? THEN excluded.fingerprint ELSE automation_candidates.fingerprint END",
        &[Text(workflow),Text(id),Text(fingerprint),Integer(i64::from(replace))])?;
    Ok(())
}

fn public_asset(item: &Value, detailed: bool) -> Value {
    let mut out = json!({});
    for key in [
        "id",
        "filename",
        "duration",
        "sample_rate",
        "channels",
        "format",
        "ucs",
        "missing",
    ] {
        out[key] = item[key].clone();
    }
    let truncate = |value: &Value, limit| -> String {
        value
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(limit)
            .collect()
    };
    out["title"] = json!(truncate(&item["title"], 240));
    out["description"] = json!(truncate(
        &item["description"],
        if detailed { 2000 } else { 160 }
    ));
    out["tags"] = json!(
        item["tags"]
            .as_array()
            .into_iter()
            .flatten()
            .take(if detailed { 100 } else { 6 })
            .map(|item| truncate(item, 100))
            .collect::<Vec<_>>()
    );
    if detailed {
        out["keywords"] = json!(truncate(&item["keywords"], 2000));
    }
    out
}
