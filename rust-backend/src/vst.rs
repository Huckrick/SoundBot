// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use hyper::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::automation_security::digest;
use crate::catalog::Catalog;
use crate::library::{Library, display_path, json_query};
use crate::server::{Reply, error, reply_json};
use crate::sqlite::{Connection, Parameter::Text};
use crate::vst_worker::State;

mod editor;

const BLOCK_FRAMES: usize = 4096;
const MAX_WORKERS: usize = 12;
static WORKERS: AtomicUsize = AtomicUsize::new(0);

struct Slot;
impl Slot {
    fn acquire() -> Result<Self> {
        if WORKERS.fetch_add(1, Ordering::AcqRel) >= MAX_WORKERS {
            WORKERS.fetch_sub(1, Ordering::Release);
            anyhow::bail!("All VST3 processing slots are in use");
        }
        Ok(Self)
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        WORKERS.fetch_sub(1, Ordering::Release);
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Plugin {
    path: PathBuf,
    class: Option<String>,
    state: Option<State>,
    #[serde(default)]
    live: Option<(String, String)>,
}

pub struct Process {
    route: Route,
    plugin: Plugin,
    rate: u32,
    channels: usize,
    values: BTreeMap<String, f64>,
}

enum Route {
    Editor(editor::AudioStream),
    Headless(Headless),
}

impl Process {
    pub(crate) fn start(
        plugin: &Plugin,
        rate: u32,
        channels: usize,
        values: &BTreeMap<String, f64>,
    ) -> Result<Self> {
        let live = match plugin.live.as_ref() {
            Some((id, instance)) => editor::AudioStream::open(id, instance, rate, channels)?,
            None => None,
        };
        let route = match live {
            Some(live) => Route::Editor(live),
            None => Route::Headless(Headless::start(plugin, rate, channels, values)?),
        };
        Ok(Self {
            route,
            plugin: plugin.clone(),
            rate,
            channels,
            values: values.clone(),
        })
    }

    pub(crate) fn process(&mut self, samples: &mut [f32]) -> Result<()> {
        ensure!(
            samples.len().is_multiple_of(self.channels),
            "Incomplete VST3 PCM frame"
        );
        for block in samples.chunks_mut(BLOCK_FRAMES * self.channels) {
            if let Route::Editor(live) = &mut self.route {
                if live.process(block)? {
                    continue;
                }
                if let Some(state) = live.last_state() {
                    self.plugin.state = Some(state);
                    self.values.clear();
                }
                self.route = Route::Headless(Headless::start(
                    &self.plugin,
                    self.rate,
                    self.channels,
                    &self.values,
                )?);
            }
            if let Route::Headless(worker) = &mut self.route {
                worker.process_block(block)?;
            }
        }
        Ok(())
    }
}

struct Headless {
    child: Child,
    input: mpsc::SyncSender<Vec<f32>>,
    output: mpsc::Receiver<Result<Vec<f32>>>,
    _slot: Slot,
}

impl Headless {
    fn start(
        plugin: &Plugin,
        rate: u32,
        channels: usize,
        values: &BTreeMap<String, f64>,
    ) -> Result<Self> {
        let (worker, input, mut output) = spawn()?;
        let (send, receiver) = mpsc::sync_channel::<Vec<f32>>(0);
        let (reply, receive) = mpsc::sync_channel(1);
        let mut process = Self {
            child: worker.child,
            input: send,
            output: receive,
            _slot: worker.slot,
        };
        let request = json!({"path":plugin.path,"class":plugin.class,"rate":rate,"channels":channels,"values":values,"state":plugin.state});
        std::thread::Builder::new()
            .name("soundbot-vst-ipc".into())
            .spawn(move || {
                let mut input = input;
                let result = (|| {
                    control(&mut input, &request)?;
                    metadata(&mut output)?;
                    if reply.send(Ok(Vec::new())).is_err() {
                        return Ok(());
                    }
                    let mut bytes = Vec::with_capacity(BLOCK_FRAMES * channels * 4);
                    while let Ok(samples) = receiver.recv() {
                        input.write_all(&u32::try_from(samples.len() / channels)?.to_le_bytes())?;
                        bytes.clear();
                        for sample in samples {
                            bytes.extend(sample.to_le_bytes());
                        }
                        input.write_all(&bytes)?;
                        input.flush()?;
                        output.read_exact(&mut bytes)?;
                        let samples = bytes
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .map(|chunk| f32::from_le_bytes(*chunk))
                            .collect();
                        if reply.send(Ok(samples)).is_err() {
                            return Ok(());
                        }
                    }
                    let _ = input.write_all(&0_u32.to_le_bytes());
                    Ok(())
                })();
                if let Err(error) = result {
                    let _ = reply.try_send(Err(error));
                }
            })?;
        if let Err(error) = process.wait(Duration::from_secs(15)) {
            process.stop();
            return Err(error);
        }
        Ok(process)
    }

    fn process_block(&mut self, samples: &mut [f32]) -> Result<()> {
        let started = std::time::Instant::now();
        let mut packet = samples.to_vec();
        loop {
            match self.input.try_send(packet) {
                Ok(()) => break,
                Err(mpsc::TrySendError::Disconnected(_)) => anyhow::bail!("VST3 worker exited"),
                Err(mpsc::TrySendError::Full(returned)) => {
                    if started.elapsed() > Duration::from_secs(3) {
                        self.stop();
                        anyhow::bail!("VST3 worker stopped responding");
                    }
                    packet = returned;
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
        let data = self.wait(Duration::from_secs(5))?;
        ensure!(
            data.len() == samples.len() && data.iter().all(|sample| sample.is_finite()),
            "VST3 returned incomplete or invalid audio"
        );
        samples.copy_from_slice(&data);
        Ok(())
    }

    fn wait(&mut self, limit: Duration) -> Result<Vec<f32>> {
        match self.output.recv_timeout(limit) {
            Ok(value) => value,
            Err(error) => {
                self.stop();
                Err(anyhow::anyhow!("VST3 worker did not respond: {error}"))
            }
        }
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Headless {
    fn drop(&mut self) {
        let (unused, _) = mpsc::sync_channel(0);
        drop(std::mem::replace(&mut self.input, unused));
        let deadline = std::time::Instant::now() + Duration::from_millis(100);
        while std::time::Instant::now() < deadline {
            if self.child.try_wait().is_ok_and(|result| result.is_some()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.stop();
    }
}

struct Worker {
    child: Child,
    slot: Slot,
}

fn spawn() -> Result<(
    Worker,
    std::process::ChildStdin,
    BufReader<std::process::ChildStdout>,
)> {
    let slot = Slot::acquire()?;
    let executable = std::env::current_exe()?;
    #[cfg(test)]
    let executable =
        std::env::var_os("SOUNDBOT_TEST_NATIVE_BINARY").map_or(executable, PathBuf::from);
    let packaged = executable.with_file_name(if cfg!(windows) {
        "soundbot-vst-worker.exe"
    } else {
        "soundbot-vst-worker"
    });
    let mut command = Command::new(if packaged.is_file() {
        packaged
    } else {
        executable
    });
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x08000000);
    let mut child = command
        .arg("--vst3-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;
    let input = child.stdin.take().context("Missing VST3 worker input")?;
    let output = BufReader::new(child.stdout.take().context("Missing VST3 worker output")?);
    Ok((Worker { child, slot }, input, output))
}

fn control(output: &mut impl Write, value: &Value) -> Result<()> {
    serde_json::to_writer(&mut *output, value)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

fn metadata(input: &mut impl BufRead) -> Result<Value> {
    let mut line = String::new();
    input.take(2 * 1024 * 1024 + 1).read_line(&mut line)?;
    ensure!(
        !line.is_empty() && line.len() <= 2 * 1024 * 1024,
        "Invalid or missing VST3 worker response"
    );
    let response: Value = serde_json::from_str(&line)?;
    if let Some(error) = response["error"].as_str() {
        anyhow::bail!("{error}");
    }
    Ok(response)
}

fn probe(plugin: &Plugin) -> Result<Value> {
    let (mut worker, mut input, mut output) = spawn()?;
    let (send, receive) = mpsc::sync_channel(1);
    let request = serde_json::to_value(plugin)?;
    std::thread::Builder::new()
        .name("soundbot-vst-probe".into())
        .spawn(move || {
            let answer = (|| {
                control(&mut input, &request)?;
                drop(input);
                metadata(&mut output)
            })();
            let _ = send.send(answer);
        })?;
    let answer = receive.recv_timeout(Duration::from_secs(15));
    if answer.is_err() {
        let _ = worker.child.kill();
    }
    let deadline = std::time::Instant::now() + Duration::from_millis(150);
    loop {
        if worker.child.try_wait()?.is_some() {
            break;
        }
        if std::time::Instant::now() >= deadline {
            let _ = worker.child.kill();
            let _ = worker.child.wait();
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    answer.context("VST3 probing exceeded its time limit")?
}

#[derive(Clone)]
pub struct Vst {
    library: Library,
    candidates: Arc<Mutex<BTreeMap<String, Plugin>>>,
    editors: Arc<Mutex<BTreeMap<String, Arc<editor::Session>>>>,
}

impl Vst {
    pub fn new(library: Library) -> Result<Self> {
        initialize(&library.connect()?)?;
        Ok(Self {
            library,
            candidates: Arc::default(),
            editors: Arc::default(),
        })
    }

    pub fn route(&self, method: &Method, action: &str, payload: Value) -> Reply {
        let segments: Vec<_> = action.split('/').collect();
        let outcome = match (method, segments.as_slice()) {
            (&Method::GET, ["plugins"]) => self.discover(),
            (&Method::POST, ["plugins", plugin, "load"]) => self.load(plugin),
            (&Method::POST, ["plugins", id, action @ ("edit" | "load-editor")]) => {
                self.edit(id, *action == "load-editor", payload)
            }
            (&Method::GET, ["editors", instance]) => self.editor_status(instance),
            (&Method::POST, ["editors", instance, action @ ("close" | "focus")]) => {
                self.editor_command(Some(instance), action)
            }
            (&Method::POST, ["editors", "close"]) => self.editor_command(None, "close"),
            _ => return error(StatusCode::NOT_FOUND, "not_found", "Unknown VST3 endpoint"),
        };
        match outcome {
            Ok(value) => reply_json(StatusCode::OK, value),
            Err(failure) => {
                eprintln!("SoundBot VST3: {failure:#}");
                error(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "vst_failed",
                    &failure.to_string(),
                )
            }
        }
    }

    fn discover(&self) -> Result<Value> {
        let mut roots = roots();
        let db = self.library.connect()?;
        roots.extend(db.query("SELECT DISTINCT path FROM vst_plugins UNION SELECT DISTINCT path FROM vst_plugin_classes",&[])?
            .into_iter().map(PathBuf::from));
        let mut seen = HashSet::new();
        let mut map = BTreeMap::new();
        let mut rows = Vec::new();
        let mut excluded = Vec::new();
        for path in installed(roots) {
            let Ok(path) = path.canonicalize() else {
                continue;
            };
            if !plugin_path(&path) || !seen.insert(path.clone()) {
                continue;
            }
            let manifest = manifest(&path);
            let vendor = manifest["Factory Info"]["Vendor"]
                .as_str()
                .unwrap_or_default();
            let classes = manifest["Classes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|class| class["Category"] == "Audio Module Class")
                .collect::<Vec<_>>();
            let fallback = path
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("VST3");
            if classes.is_empty() {
                let kind = if fallback.to_ascii_lowercase().starts_with("kontakt") {
                    "sampler"
                } else {
                    "unknown"
                };
                add(
                    &mut map,
                    &mut rows,
                    &mut excluded,
                    &path,
                    None,
                    fallback,
                    vendor,
                    kind,
                    Vec::new(),
                )?;
            }
            for class in classes {
                let Some(name) = class["Name"].as_str() else {
                    continue;
                };
                let vendor = class["Vendor"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .unwrap_or(vendor);
                let (kind, types) = categories(&class["Sub Categories"]);
                add(
                    &mut map,
                    &mut rows,
                    &mut excluded,
                    &path,
                    Some(name),
                    name,
                    vendor,
                    kind,
                    types,
                )?;
            }
        }
        rows.sort_by_cached_key(|row| {
            crate::search_text::fold(row["name"].as_str().unwrap_or_default())
        });
        excluded.sort_by_cached_key(|row| {
            crate::search_text::fold(row["name"].as_str().unwrap_or_default())
        });
        *self
            .candidates
            .lock()
            .map_err(|_| anyhow::anyhow!("VST3 catalog unavailable"))? = map;
        Ok(json!({"available":true,"plugins":rows,"excluded":excluded}))
    }

    fn load(&self, id: &str) -> Result<Value> {
        let plugin = self.candidate(id)?;
        self.register(&plugin, probe(&plugin)?)
    }

    fn candidate(&self, id: &str) -> Result<Plugin> {
        self.candidates
            .lock()
            .map_err(|_| anyhow::anyhow!("VST3 catalog unavailable"))?
            .get(id)
            .cloned()
            .context("Refresh the installed VST3 list")
    }

    fn register(&self, plugin: &Plugin, mut metadata: Value) -> Result<Value> {
        let name = metadata["name"].as_str().context("Invalid VST3 metadata")?;
        let vendor = metadata["vendor"].as_str().unwrap_or_default();
        let db = self.library.connect()?;
        let path = display_path(&plugin.path)?;
        let legacy = db.query(
            "SELECT id FROM vst_plugins WHERE path=? AND name=?",
            &[Text(&path), Text(name)],
        )?;
        let plugin_id = legacy
            .into_iter()
            .next()
            .unwrap_or_else(crate::automation_security::id);
        let ids=db.query("INSERT INTO vst_plugin_classes(id,path,name,vendor,types,parameters) VALUES(?,?,?,?,'[]',?)
            ON CONFLICT(path,name) DO UPDATE SET vendor=excluded.vendor,parameters=excluded.parameters RETURNING id",
            &[Text(&plugin_id),Text(&path),Text(name),Text(vendor),Text(&metadata["parameters"].to_string())])?;
        metadata["id"] = json!(ids[0]);
        metadata["types"] = json!([]);
        Ok(metadata)
    }
}

#[allow(clippy::too_many_arguments)] // One row is written to the public list and private candidate map together.
fn add(
    map: &mut BTreeMap<String, Plugin>,
    rows: &mut Vec<Value>,
    excluded: &mut Vec<Value>,
    path: &Path,
    class: Option<&str>,
    name: &str,
    vendor: &str,
    kind: &str,
    types: Vec<&str>,
) -> Result<()> {
    if matches!(kind, "synth" | "sampler" | "instrument" | "generator") {
        excluded.push(json!({"name":name,"vendor":vendor,"kind":kind}));
        return Ok(());
    }
    let path_name = display_path(path)?;
    let path_name = if cfg!(windows) {
        path_name.to_lowercase()
    } else {
        path_name
    };
    let key = digest(format!("{path_name}\0{}", class.unwrap_or_default()).as_bytes());
    rows.push(json!({"id":key,"name":name,"vendor":vendor,"kind":kind,"types":types}));
    map.insert(
        key,
        Plugin {
            path: path.to_owned(),
            class: class.map(str::to_owned),
            state: None,
            live: None,
        },
    );
    Ok(())
}

fn roots() -> Vec<PathBuf> {
    if cfg!(windows) {
        let user = std::env::var_os("LOCALAPPDATA")
            .map(|root| PathBuf::from(root).join("Programs/Common/VST3"));
        let common = std::env::var_os("CommonProgramW6432")
            .or_else(|| std::env::var_os("CommonProgramFiles"))
            .map(|root| PathBuf::from(root).join("VST3"));
        [user, common].into_iter().flatten().collect()
    } else if cfg!(target_os = "macos") {
        [
            std::env::var_os("HOME")
                .map(|root| PathBuf::from(root).join("Library/Audio/Plug-Ins/VST3")),
            Some(PathBuf::from("/Library/Audio/Plug-Ins/VST3")),
        ]
        .into_iter()
        .flatten()
        .collect()
    } else {
        [
            std::env::var_os("HOME").map(|root| PathBuf::from(root).join(".vst3")),
            Some("/usr/local/lib/vst3".into()),
            Some("/usr/lib/vst3".into()),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

fn installed(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut result = Vec::new();
    let mut seen = 0;
    while let Some(path) = paths.pop() {
        if plugin_path(&path) {
            result.push(path);
            continue;
        }
        let Ok(entries) = fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > 100_000 {
                return result;
            }
            if let Ok(kind) = entry.file_type()
                && (kind.is_dir() || plugin_path(&entry.path()))
            {
                paths.push(entry.path());
            }
        }
    }
    result
}

fn plugin_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|value| value.eq_ignore_ascii_case("vst3"))
}

fn manifest(path: &Path) -> Value {
    for entry in [
        "Contents/Resources/moduleinfo.json",
        "Contents/moduleinfo.json",
    ] {
        if let Ok(file) = fs::File::open(path.join(entry)) {
            let mut bytes = Vec::new();
            if file.take(256 * 1024 + 1).read_to_end(&mut bytes).is_ok()
                && bytes.len() <= 256 * 1024
                && let Ok(value) =
                    serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
            {
                return value;
            }
        }
    }
    Value::Null
}

fn categories(value: &Value) -> (&'static str, Vec<&'static str>) {
    let items = if let Some(items) = value.as_array() {
        items.iter().filter_map(Value::as_str).collect::<Vec<_>>()
    } else {
        value.as_str().into_iter().collect()
    };
    let tags: HashSet<_> = items
        .iter()
        .flat_map(|value| value.split('|'))
        .map(|tag| tag.trim().to_ascii_lowercase())
        .collect();
    for kind in ["synth", "sampler", "instrument"] {
        if tags.contains(kind) {
            return (kind, Vec::new());
        }
    }
    if tags.contains("generator") && !tags.contains("fx") {
        return ("generator", Vec::new());
    }
    let types: Vec<_> = [
        "analyzer",
        "delay",
        "distortion",
        "dynamics",
        "eq",
        "filter",
        "modulation",
        "restoration",
        "reverb",
        "spatial",
        "utility",
        "mastering",
    ]
    .into_iter()
    .filter(|kind| tags.contains(*kind))
    .collect();
    (
        if tags.contains("fx") || !types.is_empty() {
            "effect"
        } else {
            "unknown"
        },
        types,
    )
}

fn initialize(db: &Connection) -> Result<()> {
    db.exec("CREATE TABLE IF NOT EXISTS vst_plugins(id TEXT PRIMARY KEY,path TEXT UNIQUE NOT NULL,name TEXT NOT NULL,parameters TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS vst_plugin_classes(id TEXT PRIMARY KEY,path TEXT NOT NULL,name TEXT NOT NULL,vendor TEXT NOT NULL,
        types TEXT NOT NULL,parameters TEXT NOT NULL,UNIQUE(path,name));")
}

pub(crate) fn resolve(catalog: &Catalog, effect: &mut Value) -> Result<()> {
    if effect["kind"] != "vst3" {
        return Ok(());
    }
    let id = effect["plugin_id"]
        .as_str()
        .filter(|id| crate::automation_security::valid_hex(id, 32))
        .context("Select a registered VST3 plug-in")?;
    let db = catalog.connect()?;
    let mut plugin = registered(&db, id)?;
    plugin.state = editor::resolve_state(
        id,
        effect["plugin_state"].as_str(),
        effect["plugin_instance"].as_str(),
    )?;
    plugin.live = effect["plugin_instance"]
        .as_str()
        .filter(|value| crate::automation_security::valid_hex(value, 32))
        .map(|value| (id.to_owned(), value.to_owned()));
    effect["native_plugin"] = serde_json::to_value(plugin)?;
    Ok(())
}

fn registered(db: &Connection, id: &str) -> Result<Plugin> {
    let shape = json_query(
        db,
        "SELECT json_object('path',path,'class',name) FROM vst_plugin_classes WHERE id=?
        UNION ALL SELECT json_object('path',path,'class',name) FROM vst_plugins WHERE id=? LIMIT 1",
        &[Text(id), Text(id)],
    )?
    .pop()
    .context("VST3 is no longer registered")?;
    let plugin: Plugin = serde_json::from_value(shape)?;
    ensure!(
        plugin_path(&plugin.path) && plugin.path.exists(),
        "The registered VST3 is unavailable"
    );
    Ok(plugin)
}
