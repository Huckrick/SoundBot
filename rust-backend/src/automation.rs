// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{HashMap, HashSet, VecDeque};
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
use crate::library::{CatalogUpdate, Library, display_path, folder_key, json_query};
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

struct ClientPresence {
    client_id: String,
    name: String,
    agent: Option<String>,
    last_seen_at: f64,
    last_tool: String,
    calls: u64,
}

#[derive(Clone)]
struct WorkspaceState {
    library_id: String,
    folder: Option<String>,
    search: String,
    tag: Option<String>,
    group: Option<String>,
    selected_ids: Vec<String>,
    export_directory: Option<String>,
    auto_stage: bool,
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self {
            library_id: "default".to_owned(),
            folder: None,
            search: String::new(),
            tag: None,
            group: None,
            selected_ids: Vec::new(),
            export_directory: None,
            auto_stage: true,
        }
    }
}

impl WorkspaceState {
    fn to_json(&self) -> Value {
        json!({
            "library_id": self.library_id,
            "folder": self.folder,
            "search": self.search,
            "tag": self.tag,
            "group": self.group,
            "selected_ids": self.selected_ids,
            "export_directory": self.export_directory,
            "auto_stage": self.auto_stage,
        })
    }
}

#[derive(Default)]
struct LiveState {
    seq: u64,
    catalog_revision: u64,
    presence: HashMap<String, ClientPresence>,
    activities: VecDeque<Value>,
    workspace: WorkspaceState,
}

struct Service {
    library: Library,
    catalog: Catalog,
    profile: PathBuf,
    instance: String,
    proof: String,
    presentations: Mutex<VecDeque<Value>>,
    live: Mutex<LiveState>,
}

#[derive(Clone)]
struct Client {
    id: String,
    name: String,
    libraries: Vec<String>,
}

impl Automation {
    pub fn start(library: Library, catalog: Catalog) -> Result<Self> {
        let (wake, queued) = mpsc::sync_channel(1);
        let service = Arc::new(Service {
            catalog,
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
            live: Mutex::default(),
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
            (&Method::POST, ["ping"]) => (service.ping(&client, &payload), StatusCode::OK),
            (&Method::GET, ["context"]) => (service.context(&db, &client), StatusCode::OK),
            (&Method::POST, ["browse"]) => (service.browse(&db, &client, &payload), StatusCode::OK),
            (&Method::POST, ["search"]) => (service.search(&db, &client, &payload), StatusCode::OK),
            (&Method::POST, ["assets", "details"]) => {
                (service.inspect(&db, &client, &payload), StatusCode::OK)
            }
            (&Method::POST, ["organize"]) => {
                (service.organize(&db, &client, &payload), StatusCode::OK)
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
            (&Method::GET, ["live"]) => (self.live_status(db), StatusCode::OK),
            (&Method::PUT, ["workspace"]) => (self.update_workspace(&payload), StatusCode::OK),
            (&Method::POST, ["quick-enable"]) => (self.quick_enable(db, &payload), StatusCode::OK),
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

    fn touch_presence(&self, client: &Client, tool: &str, agent: Option<String>) {
        if let Ok(mut live) = self.live.lock() {
            let now = clock();
            let entry = live
                .presence
                .entry(client.id.clone())
                .or_insert_with(|| ClientPresence {
                    client_id: client.id.clone(),
                    name: client.name.clone(),
                    agent: None,
                    last_seen_at: now,
                    last_tool: tool.to_owned(),
                    calls: 0,
                });
            entry.name = client.name.clone();
            if agent.is_some() {
                entry.agent = agent;
            }
            entry.last_seen_at = now;
            entry.last_tool = tool.to_owned();
            entry.calls = entry.calls.saturating_add(1);
        }
    }

    pub(super) fn record_activity(
        &self,
        client: &Client,
        tool: &str,
        summary: String,
        extra: Value,
    ) -> u64 {
        let Ok(mut live) = self.live.lock() else {
            return 0;
        };
        let now = clock();
        let entry = live
            .presence
            .entry(client.id.clone())
            .or_insert_with(|| ClientPresence {
                client_id: client.id.clone(),
                name: client.name.clone(),
                agent: None,
                last_seen_at: now,
                last_tool: tool.to_owned(),
                calls: 0,
            });
        entry.name = client.name.clone();
        entry.last_seen_at = now;
        entry.last_tool = tool.to_owned();
        entry.calls = entry.calls.saturating_add(1);
        live.seq = live.seq.saturating_add(1);
        let seq = live.seq;
        let mut item = json!({
            "seq": seq,
            "time": now,
            "client_id": client.id,
            "client_name": client.name,
            "tool": tool,
            "summary": summary,
        });
        if let (Some(target), Some(source)) = (item.as_object_mut(), extra.as_object()) {
            for (k, v) in source {
                target.insert(k.clone(), v.clone());
            }
        }
        if live.activities.len() >= 60 {
            live.activities.pop_front();
        }
        live.activities.push_back(item);
        seq
    }

    pub(super) fn workspace_snapshot(&self) -> WorkspaceState {
        self.live
            .lock()
            .map(|live| live.workspace.clone())
            .unwrap_or_default()
    }

    pub(super) fn default_export_dir(&self) -> Result<PathBuf> {
        let workspace = self.workspace_snapshot();
        if let Some(dir) = workspace.export_directory.as_deref() {
            let candidate = Path::new(dir);
            if candidate.is_absolute()
                && let Ok(physical) = candidate.canonicalize()
                && physical.is_dir()
            {
                return Ok(physical);
            }
        }
        let fallback = self.profile.join("exports");
        fs::create_dir_all(&fallback)?;
        Ok(fallback.canonicalize().unwrap_or(fallback))
    }

    fn client_export_dir(&self, db: &Connection, client: &Client) -> Result<PathBuf> {
        let paths = db.query(
            "SELECT path FROM automation_directories WHERE client_id=? ORDER BY rowid",
            &[Text(&client.id)],
        )?;
        for path in paths {
            let registered = PathBuf::from(&path);
            if registered.is_dir()
                && display_path(&registered.canonicalize()?)? == path
                && !self.is_protected_library_dir(db, &registered)?
            {
                return Ok(registered);
            }
        }
        let fallback = self.default_export_dir()?;
        if self.is_protected_library_dir(db, &fallback)? {
            return Err(audio_job::source_protected());
        }
        Ok(fallback)
    }

    pub(super) fn is_protected_library_dir(&self, db: &Connection, target: &Path) -> Result<bool> {
        let Ok(physical) = target.canonicalize() else {
            return Ok(false);
        };
        let target_key = folder_key(&physical)?;
        let sources = db.query(
            "SELECT DISTINCT canonical_path FROM library_sources WHERE canonical_path IS NOT NULL AND canonical_path != ''",
            &[],
        )?;
        for source in sources {
            let source_key = folder_key(Path::new(&source)).unwrap_or(source);
            let source_trim = source_key.trim_end_matches('/');
            if source_trim.is_empty() {
                continue;
            }
            if target_key == source_trim
                || target_key
                    .strip_prefix(source_trim)
                    .is_some_and(|rest| rest.starts_with('/'))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn live_status(&self, db: &Connection) -> Result<Value> {
        let settings = self.settings(db)?;
        let now = clock();
        let default_export = self
            .default_export_dir()
            .ok()
            .and_then(|p| display_path(&p).ok());
        let (seq, catalog_revision, workspace, activities, presence_map) = {
            let live = self
                .live
                .lock()
                .map_err(|_| anyhow::anyhow!("Live state unavailable"))?;
            let presence: HashMap<String, Value> = live
                .presence
                .iter()
                .map(|(id, p)| {
                    (
                        id.clone(),
                        json!({
                            "client_id": p.client_id,
                            "name": p.name,
                            "agent": p.agent,
                            "last_seen_at": p.last_seen_at,
                            "last_tool": p.last_tool,
                            "calls": p.calls,
                            "online": (now - p.last_seen_at) <= 120.0,
                        }),
                    )
                })
                .collect();
            (
                live.seq,
                live.catalog_revision,
                live.workspace.to_json(),
                live.activities.iter().cloned().collect::<Vec<_>>(),
                presence,
            )
        };
        let clients: Vec<Value> = settings["clients"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|mut client| {
                if let Some(id) = client["id"].as_str()
                    && let Some(p) = presence_map.get(id)
                {
                    client["online"] = p["online"].clone();
                    client["last_seen_at"] = p["last_seen_at"].clone();
                    client["last_tool"] = p["last_tool"].clone();
                    client["agent"] = p["agent"].clone();
                    client["calls"] = p["calls"].clone();
                } else {
                    client["online"] = json!(false);
                    client["calls"] = json!(0);
                }
                client
            })
            .collect();
        let presentations = self
            .presentations
            .lock()
            .map(|q| q.iter().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        Ok(json!({
            "seq": seq,
            "catalog_revision": catalog_revision,
            "enabled": settings["enabled"],
            "clients": clients,
            "workspace": workspace,
            "default_export_directory": default_export,
            "activities": activities,
            "presentations": presentations,
        }))
    }

    fn update_workspace(&self, payload: &Value) -> Result<Value> {
        let mut live = self
            .live
            .lock()
            .map_err(|_| anyhow::anyhow!("Live state unavailable"))?;
        if let Some(library_id) = payload["library_id"].as_str()
            && !library_id.is_empty()
            && library_id.len() <= 128
        {
            live.workspace.library_id = library_id.to_owned();
        }
        if payload.get("folder").is_some() {
            live.workspace.folder = payload["folder"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 32768)
                .map(str::to_owned);
        }
        if let Some(search) = payload["search"].as_str() {
            live.workspace.search = search.chars().take(300).collect();
        }
        if payload.get("tag").is_some() {
            live.workspace.tag = payload["tag"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 200)
                .map(str::to_owned);
        }
        if payload.get("group").is_some() {
            live.workspace.group = payload["group"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 128)
                .map(str::to_owned);
        }
        if let Some(selected) = payload["selected_ids"].as_array() {
            live.workspace.selected_ids = selected
                .iter()
                .filter_map(|v| v.as_str().filter(|s| !s.is_empty() && s.len() <= 64))
                .take(200)
                .map(str::to_owned)
                .collect();
        }
        if payload.get("export_directory").is_some() {
            live.workspace.export_directory = payload["export_directory"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 32768 && Path::new(s).is_absolute())
                .map(str::to_owned);
        }
        if let Some(auto_stage) = payload["auto_stage"].as_bool() {
            live.workspace.auto_stage = auto_stage;
        }
        Ok(live.workspace.to_json())
    }

    fn quick_enable(&self, db: &Connection, payload: &Value) -> Result<Value> {
        let enabled = payload["enabled"].as_bool().unwrap_or(true);
        if !enabled {
            return self.enable(db, &json!({"enabled": false}));
        }
        let existing = self.settings(db)?;
        let clients = existing["clients"].as_array().cloned().unwrap_or_default();
        let active_client_id = if let Some(first) = clients.first().and_then(|c| c["id"].as_str()) {
            db.query("UPDATE automation_settings SET value='true' WHERE key='enabled'", &[])?;
            first.to_owned()
        } else {
            let name = payload["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 80)
                .unwrap_or("SoundBot MCP");
            let created = self.create_client(
                db,
                &json!({
                    "name": name,
                    "library_ids": ["*"],
                    "directories": []
                }),
            )?;
            created["id"].as_str().unwrap_or_default().to_owned()
        };
        let mut live = self.live_status(db)?;
        live["active_client_id"] = json!(active_client_id);
        Ok(live)
    }

    fn ping(&self, client: &Client, payload: &Value) -> Result<Value> {
        let agent = payload["client_info"]["name"]
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        self.touch_presence(client, "connected", agent);
        Ok(json!({"ok": true, "instance_id": self.instance}))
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
            if *library != "*" && !self.catalog.project_exists(library)? {
                return Err(fault(
                    StatusCode::NOT_FOUND,
                    "library_unavailable",
                    "Choose existing libraries",
                ));
            }
        }
        let raw_dirs = payload
            .get("directories")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if raw_dirs.len() > 20 {
            return Err(invalid());
        }
        let mut directories: Vec<PathBuf> = raw_dirs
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
        // The first available destination is the default. Keep the user's order.
        let mut unique = HashSet::new();
        directories.retain(|directory| unique.insert(directory.clone()));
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
        if let Ok(mut live) = self.live.lock() {
            live.presence.remove(id);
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
        if !client
            .libraries
            .iter()
            .any(|candidate| candidate == "*" || candidate == id)
        {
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

    fn accessible_libraries(&self, client: &Client) -> Result<Vec<Value>> {
        let all = client.libraries.iter().any(|candidate| candidate == "*");
        let projects = self.catalog.projects()?;
        let items = projects["projects"]
            .as_array()
            .or_else(|| projects.as_array());
        let mut libraries = Vec::new();
        for item in items.into_iter().flatten() {
            let Some(id) = item["id"].as_str() else {
                continue;
            };
            if all || client.libraries.iter().any(|candidate| candidate == id) {
                libraries.push(json!({
                    "id": id,
                    "name": item["name"],
                    "file_count": item["file_count"],
                }));
            }
        }
        Ok(libraries)
    }

    pub(super) fn resolve_library(&self, client: &Client, requested: Option<&str>) -> Result<String> {
        if let Some(id) = requested.filter(|value| !value.is_empty()) {
            self.library(client, id)?;
            return Ok(id.to_owned());
        }
        let workspace = self.workspace_snapshot();
        if !workspace.library_id.is_empty() && self.library(client, &workspace.library_id).is_ok() {
            return Ok(workspace.library_id);
        }
        let libraries = self.accessible_libraries(client)?;
        libraries
            .first()
            .and_then(|item| item["id"].as_str())
            .map(str::to_owned)
            .ok_or_else(|| {
                fault(
                    StatusCode::NOT_FOUND,
                    "library_unavailable",
                    "No accessible library is available",
                )
            })
    }

    pub(super) fn resolve_folder(
        &self,
        db: &Connection,
        project: &str,
        requested: Option<&str>,
        use_active_folder: bool,
    ) -> Result<Option<String>> {
        let Some(raw) = requested.map(str::trim).filter(|s| !s.is_empty()) else {
            if use_active_folder {
                let workspace = self.workspace_snapshot();
                if workspace.library_id == project {
                    return Ok(workspace.folder);
                }
            }
            return Ok(None);
        };
        if let Ok(physical) = Path::new(raw).canonicalize() {
            return Ok(Some(crate::library::path_key(&physical)?));
        }
        let needle = raw.replace('\\', "/").trim_matches('/').to_ascii_lowercase();
        let folders = db.query(
            "SELECT DISTINCT soundbot_parent(canonical_path) FROM files WHERE project_id=? AND canonical_path IS NOT NULL",
            &[Text(project)],
        )?;
        let mut suffix_match = None;
        let mut contains_match = None;
        for folder in folders {
            let norm = folder.replace('\\', "/").trim_end_matches('/').to_ascii_lowercase();
            if norm == needle {
                return Ok(Some(folder));
            }
            if suffix_match.is_none()
                && (norm.ends_with(&format!("/{needle}")) || norm == needle)
            {
                suffix_match = Some(folder);
            } else if contains_match.is_none() && norm.contains(&needle) {
                contains_match = Some(folder);
            }
        }
        Ok(Some(
            suffix_match
                .or(contains_match)
                .unwrap_or_else(|| raw.to_owned()),
        ))
    }

    pub(super) fn ensure_workflow(
        &self,
        db: &Connection,
        client: &Client,
        workflow_id: Option<&str>,
        project: &str,
        budget: f64,
        query: &Value,
    ) -> Result<String> {
        if let Some(id) = workflow_id {
            let previous = self.workflow(db, client, id)?;
            if previous["project_id"] != project {
                return Err(fault(
                    StatusCode::CONFLICT,
                    "workflow_library_mismatch",
                    "A workflow belongs to one library",
                ));
            }
            return Ok(id.to_owned());
        }
        let id = security::id();
        let now = clock();
        db.query(
            "INSERT INTO automation_workflows(id,client_id,project_id,budget,query_json,created_at,updated_at)
             VALUES(?,?,?,?,?,?,?)",
            &[
                Text(&id),
                Text(&client.id),
                Text(project),
                Real(budget),
                Text(&query.to_string()),
                Real(now),
                Real(now),
            ],
        )?;
        Ok(id)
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

    fn visible_focus(&self, libraries: &[Value]) -> Value {
        let workspace = self.workspace_snapshot();
        if libraries
            .iter()
            .any(|library| library["id"] == workspace.library_id)
        {
            workspace.to_json()
        } else {
            Value::Null
        }
    }

    fn context(&self, db: &Connection, client: &Client) -> Result<Value> {
        self.touch_presence(client, "get_context", None);
        let libraries = self.accessible_libraries(client)?;
        let dirs = db.query_map(
            "SELECT id,path FROM automation_directories WHERE client_id=? ORDER BY rowid",
            &[Text(&client.id)],
            |row| {
                let path = row.text(1)?;
                let name = Path::new(&path)
                    .file_name()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_default();
                Ok(json!({
                    "id": row.text(0)?,
                    "name": name,
                    "path": path,
                }))
            },
        )?;
        let default_export = self
            .client_export_dir(db, client)
            .ok()
            .and_then(|p| display_path(&p).ok());
        Ok(json!({
            "connected": true,
            "version": env!("CARGO_PKG_VERSION"),
            "instance_id": self.instance,
            "libraries": libraries,
            "active_focus": self.visible_focus(&libraries),
            "output_directories": dirs,
            "default_export_directory": default_export,
            "free_export": true,
            "source_protection": "read_only_original_files",
            "builtin_effect_parameters": crate::mcp::contract()["builtin_effect_parameters"],
            "defaults": {
                "search_page": 20,
                "preview_seconds": 6,
                "preview_batch": 3,
                "audio_budget_seconds": 120,
                "review_rounds": 3,
                "review_candidates": 9
            },
            "capabilities": {
                "keyword_search": true,
                "browse_library": true,
                "organize_library": true,
                "direct_stage_control": true,
                "free_export": true,
                "audio_preview": true,
                "audio_content_type": "audio/wav",
                "preview_index": true,
                "render_audition": true,
                "direct_asset_audition": true,
                "master_effects": true,
                "audio_budget_max_seconds": 3600,
                "mix_render": true,
                "builtin_effects": ["eq", "compressor", "reverb", "normalize"],
                "preview_max_seconds": 30,
                "render_tracks": 32,
                "render_clips": 128,
                "render_max_seconds": 600,
                "render_max_bytes": 256 * 1024 * 1024
            }
        }))
    }

    fn browse(&self, db: &Connection, client: &Client, payload: &Value) -> Result<Value> {
        let project = self.resolve_library(client, payload["library_id"].as_str())?;
        let folder = self.resolve_folder(db, &project, payload["folder"].as_str(), false)?;
        let folders = self.catalog.folders(&project, folder.clone())?;
        let include_facets = payload["include_facets"].as_bool().unwrap_or(true);
        let facets = if include_facets {
            Some(self.catalog.facets(&project)?)
        } else {
            None
        };
        let libraries = self.accessible_libraries(client)?;
        self.record_activity(
            client,
            "browse_library",
            format!(
                "浏览音效库{}",
                folder
                    .as_deref()
                    .and_then(|f| f.rsplit('/').next())
                    .map(|name| format!(" · {name}"))
                    .unwrap_or_default()
            ),
            json!({"library_id": project, "folder": folder}),
        );
        let mut out = json!({
            "library_id": project,
            "libraries": libraries,
            "active_focus": self.visible_focus(&libraries),
            "folder": folder,
            "folders": folders,
        });
        if let Some(facets) = facets {
            out["tags"] = facets["tags"].clone();
            out["tag_folders"] = facets["tag_folders"].clone();
            out["groups"] = facets["groups"].clone();
            out["ucs_categories"] = facets["ucs"].clone();
        }
        Ok(out)
    }

    fn search(&self, db: &Connection, client: &Client, payload: &Value) -> Result<Value> {
        let project = match (
            payload["workflow_id"].as_str(),
            payload["library_id"].as_str(),
        ) {
            (Some(id), None) => {
                field(&self.workflow(db, client, id)?, "project_id", 128)?.to_owned()
            }
            (_, requested) => self.resolve_library(client, requested)?,
        };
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
        let use_active_folder = payload["use_active_folder"].as_bool().unwrap_or(false);
        let resolved_folder =
            self.resolve_folder(db, &project, payload["folder"].as_str(), use_active_folder)?;
        if let Some(folder) = &resolved_folder {
            query["folder"] = json!(folder);
        }
        let text = payload["query"].as_str().unwrap_or_default();
        if text.chars().count() > 300 {
            return Err(invalid());
        }
        query["query"] = json!(text);
        let signature = security::digest(serde_json::to_vec(&(&project, &query))?.as_slice());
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
        filters.include_total = Some(payload["cursor"].is_null());
        let page = self.catalog.find(&project, &filters)?;
        let files = page["files"]
            .as_array()
            .context("Catalog returned no file list")?;
        let budget = number(payload, "audio_budget_seconds", 120.0, 1.0, 3600.0)?;
        let workflow = db.transaction(|| {
            let workflow = self.ensure_workflow(
                db,
                client,
                payload["workflow_id"].as_str(),
                &project,
                budget,
                &query,
            )?;
            for item in files {
                save_candidate(db, &workflow, item, true)?;
            }
            db.query(
                "UPDATE automation_workflows SET query_json=?,query_count=query_count+1,updated_at=? WHERE id=?",
                &[Text(&query.to_string()), Real(clock()), Text(&workflow)],
            )?;
            Ok(workflow)
        })?;
        let next = (!page["next_cursor"].is_null())
            .then(|| json!({"query":signature,"position":page["next_cursor"]}).to_string());
        let total = page["total"].as_u64();
        let summary_label = if !text.is_empty() {
            format!("检索「{text}」· {} 条", total.unwrap_or(files.len() as u64))
        } else if let Some(folder) = &resolved_folder {
            let name = folder.rsplit('/').next().unwrap_or(folder);
            format!("检索目录「{name}」· {} 条", total.unwrap_or(files.len() as u64))
        } else {
            format!("浏览音效 · {} 条", total.unwrap_or(files.len() as u64))
        };
        self.record_activity(
            client,
            "search_sounds",
            summary_label,
            json!({
                "library_id": project,
                "workflow_id": workflow,
                "query": text,
                "folder": resolved_folder,
                "count": files.len(),
                "total": total,
            }),
        );
        Ok(json!({
            "workflow_id": workflow,
            "library_id": project,
            "folder_used": resolved_folder,
            "usage": self.workflow(db, client, &workflow)?["usage"],
            "total": total,
            "files": files.iter().map(|item| public_asset(item, false)).collect::<Vec<_>>(),
            "next_cursor": next,
            "has_more": next.is_some(),
            "audio_decoded_seconds": 0
        }))
    }

    fn inspect(&self, db: &Connection, client: &Client, payload: &Value) -> Result<Value> {
        let (id, project) = if let Some(workflow_id) = payload["workflow_id"].as_str() {
            let workflow = self.workflow(db, client, workflow_id)?;
            (
                workflow_id.to_owned(),
                field(&workflow, "project_id", 128)?.to_owned(),
            )
        } else {
            let project = self.resolve_library(client, payload["library_id"].as_str())?;
            let id = db.transaction(|| {
                self.ensure_workflow(db, client, None, &project, 120.0, &json!({}))
            })?;
            (id, project)
        };
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for asset in list(payload, "asset_ids", 50)? {
            let asset = asset
                .as_str()
                .filter(|asset| !asset.is_empty() && asset.len() <= 64)
                .ok_or_else(invalid)?;
            if !seen.insert(asset) {
                continue;
            }
            let item = self
                .catalog
                .item(&project, asset)?
                .ok_or_else(asset_unavailable)?;
            items.push(item);
        }
        db.transaction(|| {
            for item in &items {
                save_candidate(db, &id, item, false)?;
            }
            Ok(())
        })?;
        self.touch_presence(client, "inspect_sounds", None);
        Ok(json!({
            "workflow_id": id,
            "library_id": project,
            "usage": self.workflow(db, client, &id)?["usage"],
            "files": items.iter().map(|item| public_asset(item, true)).collect::<Vec<_>>()
        }))
    }

    fn organize(&self, db: &Connection, client: &Client, payload: &Value) -> Result<Value> {
        let action = field(payload, "action", 64)?;
        if action == "create_library" {
            let name = field(payload, "name", 120)?.trim();
            if name.is_empty() {
                return Err(invalid());
            }
            let description = payload["description"].as_str().unwrap_or("");
            let created = self.library.create_project(name, description)?;
            let new_id = created["project_id"].as_str().unwrap_or_default().to_owned();
            // Grant this client access to the newly created library if not already wildcarded.
            if !client.libraries.iter().any(|c| c == "*" || c == &new_id) {
                let mut libs = client.libraries.clone();
                libs.push(new_id.clone());
                db.query(
                    "UPDATE automation_clients SET libraries=? WHERE id=?",
                    &[Text(&serde_json::to_string(&libs)?), Text(&client.id)],
                )?;
            }
            if let Ok(mut live) = self.live.lock() {
                live.catalog_revision = live.catalog_revision.saturating_add(1);
            }
            self.record_activity(
                client,
                "organize_library",
                format!("创建音效库「{name}」"),
                json!({"action": action, "library_id": new_id}),
            );
            return Ok(json!({"ok": true, "action": action, "library_id": new_id, "name": name}));
        }

        let project = self.resolve_library(client, payload["library_id"].as_str())?;
        let read_ids = |required: bool| -> Result<Vec<String>> {
            let Some(arr) = payload.get("asset_ids").and_then(Value::as_array) else {
                return if required { Err(invalid()) } else { Ok(Vec::new()) };
            };
            if (required && arr.is_empty()) || arr.len() > 500 {
                return Err(invalid());
            }
            arr.iter()
                .map(|v| {
                    v.as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 64)
                        .map(str::to_owned)
                        .ok_or_else(invalid)
                })
                .collect()
        };
        let read_tags = || -> Result<Vec<String>> {
            let arr = payload["tags"].as_array().ok_or_else(invalid)?;
            if arr.len() > 100 {
                return Err(invalid());
            }
            let mut out = Vec::new();
            for item in arr {
                let tag = item
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && s.chars().count() <= 100)
                    .ok_or_else(invalid)?;
                if !out.iter().any(|existing: &String| existing == tag) {
                    out.push(tag.to_owned());
                }
            }
            Ok(out)
        };

        let (result, summary) = match action {
            "add_tags" => {
                let ids = read_ids(true)?;
                let tags = read_tags()?;
                if tags.is_empty() {
                    return Err(invalid());
                }
                let updated = self.library.update_assets(
                    &project,
                    CatalogUpdate {
                        ids: ids.clone(),
                        action: "tags".to_owned(),
                        value: json!(tags),
                    },
                )?;
                (
                    json!({"ok": true, "action": action, "library_id": project, "updated": updated, "tags": tags}),
                    format!("为 {updated} 个素材添加标签：{}", tags.join(", ")),
                )
            }
            "remove_tags" | "set_tags" => {
                let ids = read_ids(true)?;
                let tags = read_tags()?;
                let selection = serde_json::to_string(&ids)?;
                let updated = db.transaction(|| {
                    let records = json_query(
                        db,
                        "SELECT json_object('uuid',file_uuid,'tags',json(coalesce(nullif(tags,''),'[]')))
                         FROM files WHERE project_id=? AND file_uuid IN (SELECT value FROM json_each(?))",
                        &[Text(&project), Text(&selection)],
                    )?;
                    for row in &records {
                        let uuid = row["uuid"].as_str().context("Invalid asset UUID")?;
                        let next_tags: Vec<String> = if action == "set_tags" {
                            tags.clone()
                        } else {
                            let existing: Vec<String> = serde_json::from_value(row["tags"].clone())?;
                            existing
                                .into_iter()
                                .filter(|t| !tags.iter().any(|r| r == t))
                                .collect()
                        };
                        db.query(
                            "UPDATE files SET tags=? WHERE project_id=? AND file_uuid=?",
                            &[Text(&serde_json::to_string(&next_tags)?), Text(&project), Text(uuid)],
                        )?;
                    }
                    Ok(records.len())
                })?;
                let verb = if action == "set_tags" { "设置标签" } else { "移除标签" };
                (
                    json!({"ok": true, "action": action, "library_id": project, "updated": updated, "tags": tags}),
                    format!("为 {updated} 个素材{verb}"),
                )
            }
            "favorite" | "unfavorite" => {
                let ids = read_ids(true)?;
                let flag = action == "favorite";
                let updated = self.library.update_assets(
                    &project,
                    CatalogUpdate {
                        ids,
                        action: "favorite".to_owned(),
                        value: json!(flag),
                    },
                )?;
                (
                    json!({"ok": true, "action": action, "library_id": project, "updated": updated, "favorite": flag}),
                    format!("{}{updated} 个素材", if flag { "收藏了 " } else { "取消收藏 " }),
                )
            }
            "set_metadata" => {
                let ids = read_ids(true)?;
                let title = payload["title"].as_str();
                let description = payload["description"].as_str();
                let ucs = payload["ucs"].as_str();
                let tags = if payload.get("tags").is_some() && !payload["tags"].is_null() {
                    Some(serde_json::to_string(&read_tags()?)?)
                } else {
                    None
                };
                if title.is_some_and(|s| s.chars().count() > 255)
                    || description.is_some_and(|s| s.chars().count() > 4096)
                    || ucs.is_some_and(|s| s.chars().count() > 128)
                {
                    return Err(invalid());
                }
                let selection = serde_json::to_string(&ids)?;
                let updated = db.transaction(|| {
                    let count = db
                        .query(
                            "UPDATE files SET
                                user_title = coalesce(?, user_title),
                                user_description = coalesce(?, user_description),
                                ucs = coalesce(?, ucs),
                                tags = coalesce(?, tags)
                             WHERE project_id=? AND file_uuid IN (SELECT value FROM json_each(?))
                             RETURNING file_uuid",
                            &[
                                title.map_or(Null, Text),
                                description.map_or(Null, Text),
                                ucs.map_or(Null, Text),
                                tags.as_deref().map_or(Null, Text),
                                Text(&project),
                                Text(&selection),
                            ],
                        )?
                        .len();
                    Ok(count)
                })?;
                (
                    json!({"ok": true, "action": action, "library_id": project, "updated": updated}),
                    format!("更新了 {updated} 个素材的元数据/分类"),
                )
            }
            "create_group" => {
                let name = field(payload, "name", 120)?.trim();
                if name.is_empty() {
                    return Err(invalid());
                }
                let created = self.library.create_group(
                    &project,
                    &json!({
                        "name": name,
                        "description": payload["description"].as_str().unwrap_or(""),
                        "color": payload["color"].as_str().unwrap_or("#3b82f6"),
                    }),
                )?;
                let group_id = created["folder_id"].as_str().unwrap_or_default().to_owned();
                let ids = read_ids(false)?;
                let added = if !ids.is_empty() {
                    self.library.update_assets(
                        &project,
                        CatalogUpdate {
                            ids,
                            action: "group".to_owned(),
                            value: json!(group_id),
                        },
                    )?
                } else {
                    0
                };
                (
                    json!({"ok": true, "action": action, "library_id": project, "group_id": group_id, "name": name, "added": added}),
                    format!("创建分组「{name}」{}", if added > 0 { format!("并归入 {added} 个素材") } else { String::new() }),
                )
            }
            "rename_group" => {
                let group_id = field(payload, "group_id", 128)?;
                let name = field(payload, "name", 120)?.trim();
                if name.is_empty() {
                    return Err(invalid());
                }
                if !self.library.edit_group(&project, group_id, &json!({"name": name}))? {
                    return Err(fault(StatusCode::NOT_FOUND, "group_not_found", "Group not found"));
                }
                (
                    json!({"ok": true, "action": action, "library_id": project, "group_id": group_id, "name": name}),
                    format!("重命名分组为「{name}」"),
                )
            }
            "add_to_group" | "remove_from_group" => {
                let ids = read_ids(true)?;
                let group_id = if let Some(id) = payload["group_id"].as_str().filter(|s| !s.is_empty()) {
                    id.to_owned()
                } else if let Some(name) = payload["group_name"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    let found = db.query(
                        "SELECT id FROM user_folders WHERE project_id=? AND lower(name)=lower(?) LIMIT 1",
                        &[Text(&project), Text(name)],
                    )?;
                    if let Some(existing) = found.into_iter().next() {
                        existing
                    } else if action == "add_to_group" && payload["create_if_missing"].as_bool().unwrap_or(true) {
                        let created = self.library.create_group(&project, &json!({"name": name}))?;
                        created["folder_id"].as_str().unwrap_or_default().to_owned()
                    } else {
                        return Err(fault(StatusCode::NOT_FOUND, "group_not_found", "Group not found"));
                    }
                } else {
                    return Err(invalid());
                };
                let op = if action == "add_to_group" { "group" } else { "ungroup" };
                let updated = self.library.update_assets(
                    &project,
                    CatalogUpdate {
                        ids,
                        action: op.to_owned(),
                        value: json!(group_id),
                    },
                )?;
                (
                    json!({"ok": true, "action": action, "library_id": project, "group_id": group_id, "updated": updated}),
                    format!(
                        "{} {updated} 个素材",
                        if action == "add_to_group" { "归入分组" } else { "移出分组" }
                    ),
                )
            }
            "create_tag_folder" => {
                let name = field(payload, "name", 120)?.trim();
                if name.is_empty() {
                    return Err(invalid());
                }
                let created = self
                    .library
                    .add_tag_folder(&project, name)?
                    .ok_or_else(invalid)?;
                (
                    json!({"ok": true, "action": action, "library_id": project, "tag_folder": created}),
                    format!("创建标签目录「{name}」"),
                )
            }
            "place_tag" => {
                let tag = field(payload, "tag", 100)?.trim();
                if tag.is_empty() {
                    return Err(invalid());
                }
                let folder = payload["tag_folder_id"].as_str().filter(|s| !s.is_empty());
                self.library.place_tag(&project, tag, folder)?;
                (
                    json!({"ok": true, "action": action, "library_id": project, "tag": tag, "tag_folder_id": folder}),
                    format!("归类标签「{tag}」"),
                )
            }
            _ => return Err(invalid()),
        };

        if let Ok(mut live) = self.live.lock() {
            live.catalog_revision = live.catalog_revision.saturating_add(1);
        }
        self.record_activity(
            client,
            "organize_library",
            summary,
            json!({"library_id": project, "action": action}),
        );
        Ok(result)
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
        "favorite",
        "missing",
    ] {
        out[key] = item[key].clone();
    }
    if let Some(folder) = item["folder_key"].as_str().filter(|s| !s.is_empty()) {
        out["folder"] = json!(folder);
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
            .take(if detailed { 100 } else { 8 })
            .map(|item| truncate(item, 100))
            .collect::<Vec<_>>()
    );
    if detailed {
        out["keywords"] = json!(truncate(&item["keywords"], 2000));
    }
    out
}
