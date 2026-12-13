// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::collections::VecDeque;
use std::sync::{
    LazyLock, Weak,
    atomic::{AtomicBool, AtomicU64},
};
use std::time::Instant;

static LIVE: LazyLock<Mutex<BTreeMap<String, Weak<Session>>>> = LazyLock::new(Mutex::default);
static STATES: LazyLock<Mutex<VecDeque<Saved>>> = LazyLock::new(Mutex::default);

struct Saved {
    token: String,
    plugin: String,
    state: State,
}

pub(super) struct Session {
    plugin: Mutex<Option<Value>>,
    state: Mutex<Option<Arc<State>>>,
    focus: AtomicBool,
    close: AtomicBool,
    closed: AtomicBool,
    leased: AtomicBool,
    frames: AtomicU64,
    routing: mpsc::SyncSender<AudioCommand>,
}

struct AudioCommand {
    value: Value,
    reply: mpsc::SyncSender<Value>,
}

pub(super) struct AudioStream {
    session: Arc<Session>,
    channels: usize,
}

impl AudioStream {
    pub(super) fn open(
        plugin: &str,
        instance: &str,
        rate: u32,
        channels: usize,
    ) -> Result<Option<Self>> {
        let Some(session) = active_session(plugin, instance) else {
            return Ok(None);
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        while session.leased.swap(true, Ordering::AcqRel) {
            if session.closing() {
                return Ok(None);
            }
            ensure!(Instant::now() < deadline, "VST3 editor audio route is busy");
            std::thread::sleep(Duration::from_millis(5));
        }
        let stream = Self { session, channels };
        if stream
            .exchange(json!({"command":"audio_begin","rate":rate,"channels":channels}))?
            .is_none()
        {
            return Ok(None);
        }
        Ok(Some(stream))
    }

    fn exchange(&self, value: Value) -> Result<Option<Value>> {
        if self.session.closing() {
            return Ok(None);
        }
        let (reply, result) = mpsc::sync_channel(1);
        if self
            .session
            .routing
            .try_send(AudioCommand { value, reply })
            .is_err()
        {
            if self.session.closing() {
                return Ok(None);
            }
            anyhow::bail!("VST3 editor audio route is unavailable");
        }
        match result.recv_timeout(Duration::from_secs(3)) {
            Ok(result) => {
                if let Some(error) = result["routingError"].as_str() {
                    anyhow::bail!("{error}");
                }
                Ok(Some(result))
            }
            Err(_) if self.session.closing() => Ok(None),
            Err(error) => Err(error).context("VST3 editor audio timed out"),
        }
    }

    pub(super) fn process(&self, samples: &mut [f32]) -> Result<bool> {
        let data: Vec<u8> = samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        let Some(reply) = self.exchange(json!({"command":"audio","data":STANDARD.encode(data)}))?
        else {
            return Ok(false);
        };
        let bytes = STANDARD.decode(reply["data"].as_str().context("Missing VST3 editor PCM")?)?;
        ensure!(
            bytes.len() == samples.len() * 4,
            "Invalid VST3 editor audio size"
        );
        let values = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|value| f32::from_le_bytes(*value));
        ensure!(
            values.clone().all(f32::is_finite),
            "VST3 editor returned invalid samples"
        );
        for (target, value) in samples.iter_mut().zip(values) {
            *target = value;
        }
        self.session
            .frames
            .fetch_add((samples.len() / self.channels) as u64, Ordering::Relaxed);
        Ok(true)
    }

    pub(super) fn last_state(&self) -> Option<State> {
        let deadline = Instant::now() + Duration::from_millis(250);
        while self.session.close.load(Ordering::Acquire)
            && !self.session.closed.load(Ordering::Acquire)
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.session.state.lock().ok()?.as_deref().cloned()
    }
}

impl Drop for AudioStream {
    fn drop(&mut self) {
        // The lease also orders pause/seek against the next playback request.
        let _ = self.exchange(json!({"command":"audio_end"}));
        self.session.leased.store(false, Ordering::Release);
    }
}

impl Session {
    fn closing(&self) -> bool {
        self.close.load(Ordering::Acquire) || self.closed.load(Ordering::Acquire)
    }
}

pub(super) fn resolve_state(
    plugin: &str,
    token: Option<&str>,
    instance: Option<&str>,
) -> Result<Option<State>> {
    if let Some(instance) = instance
        && let Some(state) = live_state(plugin, instance)
    {
        return Ok(Some(state.as_ref().clone()));
    }
    if let Some(token) = token {
        let store = STATES
            .lock()
            .map_err(|_| anyhow::anyhow!("VST3 state registry unavailable"))?;
        let saved = store
            .iter()
            .find(|saved| saved.token == token && saved.plugin == plugin)
            .context("The VST3 editor state expired; open the plug-in again")?;
        return Ok(Some(saved.state.clone()));
    }
    Ok(None)
}

pub(super) fn live_state(plugin: &str, instance: &str) -> Option<Arc<State>> {
    active_session(plugin, instance)?.state.lock().ok()?.clone()
}

fn active_session(plugin: &str, instance: &str) -> Option<Arc<Session>> {
    let session = LIVE.lock().ok()?.get(instance).and_then(Weak::upgrade)?;
    (!session.closing()
        && session
            .plugin
            .lock()
            .is_ok_and(|info| info.as_ref().is_some_and(|value| value["id"] == plugin)))
    .then_some(session)
}

fn keep_state(plugin: &str, state: State) -> Result<String> {
    let token = crate::automation_security::id();
    let mut store = STATES
        .lock()
        .map_err(|_| anyhow::anyhow!("VST3 state registry unavailable"))?;
    if store.len() == 64 {
        store.pop_front();
    }
    store.push_back(Saved {
        token: token.clone(),
        plugin: plugin.to_owned(),
        state,
    });
    Ok(token)
}

impl Vst {
    pub(super) fn edit(&self, id: &str, candidate: bool, payload: Value) -> Result<Value> {
        let mut plugin = if candidate {
            self.candidate(id)?
        } else {
            ensure!(
                crate::automation_security::valid_hex(id, 32),
                "Select a registered VST3 effect"
            );
            registered(&self.library.connect()?, id)?
        };
        let instance = match payload["instance"].as_str() {
            Some(instance) if crate::automation_security::valid_hex(instance, 32) => {
                instance.to_owned()
            }
            None => crate::automation_security::id(),
            _ => anyhow::bail!("Invalid VST3 editor instance"),
        };
        plugin.state = if candidate {
            None
        } else {
            resolve_state(id, payload["state"].as_str(), None)?
        };
        let (routing, commands) = mpsc::sync_channel(1);
        let session = Arc::new(Session {
            plugin: Default::default(),
            state: Default::default(),
            focus: AtomicBool::new(false),
            close: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            leased: AtomicBool::new(false),
            frames: AtomicU64::new(0),
            routing,
        });
        {
            let mut editors = self
                .editors
                .lock()
                .map_err(|_| anyhow::anyhow!("VST3 editors unavailable"))?;
            ensure!(
                editors.len() < 4 && !editors.contains_key(&instance),
                "The VST3 editor is already open or all editor slots are in use"
            );
            editors.insert(instance.clone(), session.clone());
        }
        let result = (|| {
            LIVE.lock()
                .map_err(|_| anyhow::anyhow!("VST3 editor registry unavailable"))?
                .insert(instance.clone(), Arc::downgrade(&session));
            self.run_editor(id, candidate, &payload, &plugin, &session, commands)
        })();
        session.closed.store(true, Ordering::Release);
        if let Ok(mut editors) = self.editors.lock() {
            editors.remove(&instance);
        }
        if let Ok(mut live) = LIVE.lock() {
            live.remove(&instance);
        }
        result
    }

    fn run_editor(
        &self,
        id: &str,
        candidate: bool,
        payload: &Value,
        plugin: &Plugin,
        session: &Session,
        commands: mpsc::Receiver<AudioCommand>,
    ) -> Result<Value> {
        let (mut worker, mut input, mut output) = spawn()?;
        let result = (|| {
            let mut values = payload["values"].clone();
            if values.is_null() || plugin.state.is_some() {
                values = json!({});
            }
            control(
                &mut input,
                &json!({"path":plugin.path,"class":plugin.class,"state":plugin.state,
                "editor":true,"dark":payload["dark"]==true,"values":values}),
            )?;
            let (send, receive) = mpsc::sync_channel(4);
            std::thread::Builder::new()
                .name("soundbot-vst-editor".into())
                .spawn(move || {
                    loop {
                        let event = metadata(&mut output);
                        let finished = event.as_ref().map_or(true, |event| event["closed"] == true);
                        if send.send(event).is_err() || finished {
                            break;
                        }
                    }
                })?;
            let ready = receive
                .recv_timeout(Duration::from_secs(18))
                .context("The VST3 editor did not open")??;
            ensure!(ready["ready"] == true, "The VST3 editor failed to open");
            let mut info = ready["plugin"].clone();
            if candidate {
                info = self.register(plugin, info)?;
            } else {
                info["id"] = json!(id);
            }
            let plugin_id = info["id"]
                .as_str()
                .context("Invalid VST3 plug-in ID")?
                .to_owned();
            if !ready["state"].is_null() {
                let state = serde_json::from_value(ready["state"].clone())?;
                *session
                    .state
                    .lock()
                    .map_err(|_| anyhow::anyhow!("VST3 state unavailable"))? =
                    Some(Arc::new(state));
            }
            *session
                .plugin
                .lock()
                .map_err(|_| anyhow::anyhow!("VST3 editor unavailable"))? = Some(info.clone());
            let mut closing = None;
            let mut pending: Option<mpsc::SyncSender<Value>> = None;
            loop {
                if session.focus.swap(false, Ordering::AcqRel) {
                    control(&mut input, &json!({"command":"focus"}))?;
                }
                if session.close.load(Ordering::Acquire) && closing.is_none() {
                    control(&mut input, &json!({"command":"close"}))?;
                    closing = Some(Instant::now());
                }
                if pending.is_none()
                    && closing.is_none()
                    && let Ok(command) = commands.try_recv()
                {
                    control(&mut input, &command.value)?;
                    pending = Some(command.reply);
                }
                match receive.recv_timeout(Duration::from_millis(5)) {
                    Ok(Ok(event)) => {
                        if event["closed"] == true {
                            if !event["state"].is_null() {
                                let state: State = serde_json::from_value(event["state"].clone())?;
                                *session
                                    .state
                                    .lock()
                                    .map_err(|_| anyhow::anyhow!("VST3 state unavailable"))? =
                                    Some(Arc::new(state));
                            }
                            session.closed.store(true, Ordering::Release);
                            if event["changed"] != true {
                                return Ok(json!({"plugin":info,"changed":false}));
                            }
                            let state: State = serde_json::from_value(event["state"].clone())?;
                            let token = keep_state(&plugin_id, state)?;
                            return Ok(json!({"plugin":info,"changed":true,"state":token}));
                        }
                        if event["audioRoute"] == true {
                            let reply = pending.take().context("Unexpected VST3 route reply")?;
                            let _ = reply.send(event);
                            continue;
                        }
                        if !event["state"].is_null() {
                            let state = serde_json::from_value(event["state"].clone())?;
                            *session
                                .state
                                .lock()
                                .map_err(|_| anyhow::anyhow!("VST3 state unavailable"))? =
                                Some(Arc::new(state));
                        }
                    }
                    Ok(Err(error)) => return Err(error),
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        anyhow::bail!("The VST3 editor exited unexpectedly")
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                ensure!(
                    closing.is_none_or(|start| start.elapsed() < Duration::from_secs(4)),
                    "The VST3 editor could not close cleanly"
                );
            }
        })();
        drop(input);
        let deadline = Instant::now() + Duration::from_millis(250);
        loop {
            if worker.child.try_wait()?.is_some() {
                break;
            }
            if result.is_err() || Instant::now() >= deadline {
                let _ = worker.child.kill();
                let _ = worker.child.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        result
    }

    pub(super) fn editor_status(&self, instance: &str) -> Result<Value> {
        let editors = self
            .editors
            .lock()
            .map_err(|_| anyhow::anyhow!("VST3 editors unavailable"))?;
        let session = editors.get(instance);
        let metadata = session.and_then(|session| session.plugin.lock().ok()?.clone());
        let frames = session.map_or(0, |session| session.frames.load(Ordering::Relaxed));
        Ok(json!({"ready":metadata.is_some(),"plugin":metadata,"rendered_frames":frames}))
    }

    pub(super) fn editor_command(&self, instance: Option<&str>, command: &str) -> Result<Value> {
        let editors = self
            .editors
            .lock()
            .map_err(|_| anyhow::anyhow!("VST3 editors unavailable"))?;
        let mut matched = false;
        for (key, session) in editors
            .iter()
            .filter(|(key, _)| instance.is_none_or(|instance| *key == instance))
        {
            let _ = key;
            matched = true;
            if command == "focus" {
                session.focus.store(true, Ordering::Release);
            } else {
                session.close.store(true, Ordering::Release);
            }
        }
        Ok(if command == "focus" {
            json!({"focused":matched})
        } else {
            json!({"closed":instance.is_none()||matched})
        })
    }
}
