// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, ensure};
use hyper::{Method, StatusCode};
use serde_json::{Value, json};

use crate::automation_security::id;
use crate::catalog::Catalog;
use crate::library::{Library, display_path};
use crate::native_render::{fingerprint, host_mix, stage_publish};
use crate::server::{Reply, error, reply_json};

const MAX_SOURCES: usize = 20_000;
const MAX_ENTRIES: usize = 100_000;

mod audiomesh;
mod waapi;
mod wwise;

enum Workspace {
    Folder(FolderWorkspace),
    AudioMesh(audiomesh::Workspace),
    Wwise(wwise::Workspace),
}

#[derive(Clone)]
pub struct Middleware {
    active: Arc<Mutex<Option<Workspace>>>,
    library: Library,
}

#[derive(Clone)]
pub struct Selection {
    pub token: String,
    pub path: PathBuf,
    key: String,
    identity: FileId,
    duration: f64,
    rate: u32,
    channels: u16,
    _lease: Option<Arc<audiomesh::TempMedia>>,
}

struct FolderWorkspace {
    host: String,
    project: PathBuf,
    project_id: FileId,
    directory: PathBuf,
    directory_id: FileId,
    sources: HashMap<String, PathBuf>,
    selected: Option<Selection>,
}

#[derive(PartialEq, Eq, Clone)]
struct FileId(u64, u64);

#[cfg(unix)]
fn identity(path: &Path) -> Result<FileId> {
    use std::os::unix::fs::MetadataExt;
    let metadata = path.metadata()?;
    Ok(FileId(metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn identity(path: &Path) -> Result<FileId> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, GetFileInformationByHandle,
    };
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(FileId(
        u64::from(info.dwVolumeSerialNumber),
        u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
    ))
}

fn available(path: &Path, directory: bool) -> Result<()> {
    let info = path.symlink_metadata()?;
    ensure!(
        if directory {
            info.is_dir()
        } else {
            info.is_file()
        },
        "The selected project or audio source is unavailable"
    );
    ensure!(
        path.canonicalize()? == path,
        "The selected project or audio source has moved"
    );
    Ok(())
}

impl Middleware {
    pub fn new(library: Library) -> Self {
        if let Err(error) = wwise::recover(&library) {
            eprintln!("Wwise backup recovery: {error:#}");
        }
        Self {
            active: Arc::default(),
            library,
        }
    }
    pub fn selected(&self) -> Result<Option<Selection>> {
        let workspace = self
            .active
            .lock()
            .map_err(|_| anyhow::anyhow!("Middleware state unavailable"))?;
        match workspace.as_ref() {
            Some(Workspace::Folder(workspace)) => {
                if let Some(selected) = workspace.selected.as_ref() {
                    workspace.verify_selection(selected)?;
                }
                Ok(workspace.selected.clone())
            }
            Some(Workspace::AudioMesh(workspace)) => workspace.selected(),
            Some(Workspace::Wwise(workspace)) => workspace.selected(),
            None => Ok(None),
        }
    }

    pub fn route(&self, catalog: &Catalog, method: &Method, action: &str, payload: Value) -> Reply {
        let parts: Vec<_> = action.split('/').collect();
        let result = match (method, parts.as_slice()) {
            (&Method::POST, ["connect"]) => self.connect(&payload),
            (&Method::POST, ["disconnect"]) => self.disconnect(),
            (&Method::POST, ["refresh"]) => self.refresh(),
            (&Method::POST, ["sources", source, "select"]) => {
                match percent_encoding::percent_decode_str(source).decode_utf8() {
                    Ok(source) if !source.contains(['/', '\\', '\0']) => self.select(&source),
                    _ => return crate::server::invalid_request(),
                }
            }
            (&Method::GET, ["selection", token, "waveform"]) => self.waveform(token),
            (&Method::POST, ["deliver" | "writeback"]) => self.deliver(catalog, payload),
            (&Method::POST, ["backups", backup, "restore"]) => self.restore(backup),
            _ => {
                return error(
                    StatusCode::NOT_FOUND,
                    "not_found",
                    "Unknown middleware endpoint",
                );
            }
        };
        match result {
            Ok(data) => reply_json(StatusCode::OK, data),
            Err(failure) => {
                eprintln!("SoundBot middleware: {failure:#}");
                let message = failure.to_string();
                let code = if (3..=80).contains(&message.len())
                    && message.contains('_')
                    && message.bytes().all(|byte| {
                        byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_'
                    }) {
                    message.as_str()
                } else {
                    "middleware_failed"
                };
                error(StatusCode::UNPROCESSABLE_ENTITY, code, &message)
            }
        }
    }

    fn refresh(&self) -> Result<Value> {
        let mut active = self
            .active
            .lock()
            .map_err(|_| anyhow::anyhow!("Middleware state unavailable"))?;
        match active.as_mut() {
            Some(Workspace::AudioMesh(workspace)) => {
                let result = workspace.refresh_details();
                if let Err(error) = &result
                    && matches!(
                        error.to_string().as_str(),
                        "SESSION_REVOKED" | "AAPI_ACCESS_REVOKED"
                    )
                {
                    *active = None;
                }
                result
            }
            Some(Workspace::Wwise(workspace)) => workspace.refresh(),
            _ => anyhow::bail!("SESSION_REVOKED"),
        }
    }

    fn connect(&self, payload: &Value) -> Result<Value> {
        let host = payload["host"]
            .as_str()
            .context("Choose the middleware host")?;
        let mut active = self
            .active
            .lock()
            .map_err(|_| anyhow::anyhow!("Middleware state unavailable"))?;
        if host == "audiomesh" {
            let previous = match active.as_ref() {
                Some(Workspace::AudioMesh(workspace)) => Some(workspace),
                _ => None,
            };
            let profile = self.library.database().parent().and_then(Path::parent);
            let result = audiomesh::Workspace::connect(profile, payload, previous);
            match result {
                Ok((workspace, response)) => {
                    *active = Some(Workspace::AudioMesh(workspace));
                    return Ok(response);
                }
                Err(error) => {
                    if matches!(
                        error.to_string().as_str(),
                        "SESSION_REVOKED" | "AAPI_ACCESS_REVOKED"
                    ) {
                        *active = None;
                    }
                    return Err(error);
                }
            }
        }
        if host == "wwise" {
            let (workspace, response) = wwise::Workspace::connect(payload)?;
            *active = Some(Workspace::Wwise(workspace));
            return Ok(response);
        }
        let (suffix, formats): (&str, &[&str]) = match host {
            "fmod" => (
                "fspro",
                &["wav", "aif", "aiff", "mp3", "ogg", "wma", "flac"],
            ),
            "cri" => ("atmcproject", &["wav", "aif", "aiff"]),
            _ => anyhow::bail!("This middleware protocol still requires a native adapter"),
        };
        let project = pick(payload, "project_path", false)?;
        ensure!(
            project
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case(suffix)),
            "Choose an existing {suffix} project"
        );
        let directory = pick(payload, "source_directory", true)?;
        ensure!(
            directory.parent().is_some(),
            "Choose a project media directory"
        );
        let project_id = identity(&project)?;
        let directory_id = identity(&directory)?;
        let (mut paths, truncated) = sources(&directory, formats)?;
        paths.sort_by_cached_key(|path| {
            (
                crate::search_text::fold(&path.to_string_lossy()),
                path.clone(),
            )
        });
        let mut files = HashMap::new();
        let mut rows = Vec::with_capacity(paths.len());
        for path in paths {
            let relative = path.strip_prefix(&directory)?.to_string_lossy();
            let relative = if cfg!(windows) {
                relative.replace('\\', "/")
            } else {
                relative.into_owned()
            };
            let id = id();
            rows.push(json!({"id":id,"name":path.file_name(),"path":relative}));
            files.insert(id, path);
        }
        let workspace = FolderWorkspace {
            host: host.to_owned(),
            project,
            project_id,
            directory,
            directory_id,
            sources: files,
            selected: None,
        };
        workspace.verify()?;
        let response = json!({"host":host,"delivery":"new_wave","project":workspace.public()?,
            "sources":rows,"truncated":truncated});
        *active = Some(Workspace::Folder(workspace));
        Ok(response)
    }

    fn disconnect(&self) -> Result<Value> {
        *self
            .active
            .lock()
            .map_err(|_| anyhow::anyhow!("Middleware state unavailable"))? = None;
        Ok(json!({"connected":false}))
    }

    fn select(&self, id: &str) -> Result<Value> {
        let mut active = self
            .active
            .lock()
            .map_err(|_| anyhow::anyhow!("Middleware state unavailable"))?;
        let active = match active.as_mut().context("Open a middleware project first")? {
            Workspace::Folder(workspace) => workspace,
            Workspace::AudioMesh(workspace) => return workspace.select(id),
            Workspace::Wwise(workspace) => return workspace.select(&self.library, id),
        };
        active.verify()?;
        let path = active
            .sources
            .get(id)
            .context("Select an existing middleware audio source")?;
        available(path, false)?;
        let key = fingerprint(path)?;
        let identity = identity(path)?;
        let probe = crate::audio::native_probe(path)?;
        let channels = probe["channels"]
            .as_u64()
            .filter(|channels| matches!(*channels, 1 | 2))
            .context("Choose a mono or stereo source")? as u16;
        let duration = probe["duration"]
            .as_f64()
            .filter(|duration| (0.0..=86_400.0).contains(duration) && *duration > 0.)
            .context("Invalid source duration")?;
        let selection = Selection {
            token: crate::automation_security::id(),
            path: path.to_owned(),
            key,
            identity,
            duration,
            rate: 48_000,
            channels,
            _lease: None,
        };
        active.verify_selection(&selection)?;
        let response = json!({"token":selection.token,"name":selection.path.file_name(),
            "project":active.public()?,"host":active.host,"delivery":"new_wave","duration":selection.duration,
            "sample_rate":selection.rate,"channels":selection.channels,"bits":24});
        active.selected = Some(selection);
        Ok(response)
    }

    fn waveform(&self, token: &str) -> Result<Value> {
        let selection = self
            .selected()?
            .filter(|selection| selection.token == token)
            .context("Select the middleware source again")?;
        crate::native_media::waveform_file(&selection.path)
    }

    fn deliver(&self, catalog: &Catalog, mut payload: Value) -> Result<Value> {
        let mut active = self
            .active
            .lock()
            .map_err(|_| anyhow::anyhow!("Middleware state unavailable"))?;
        let active = match active.as_mut().context("Open a middleware project first")? {
            Workspace::Folder(workspace) => workspace,
            Workspace::AudioMesh(workspace) => return workspace.deliver(catalog, payload),
            Workspace::Wwise(workspace) => {
                return workspace.deliver(&self.library, catalog, payload);
            }
        };
        let selected = active
            .selected
            .as_ref()
            .filter(|source| payload["token"] == source.token)
            .context("Select the middleware source again")?;
        active.verify_selection(selected)?;
        for track in payload["tracks"].as_array().context("Missing tracks")? {
            for clip in track["clips"].as_array().context("Missing clips")? {
                ensure!(
                    clip["wwise_token"].is_null()
                        && clip["middleware_token"]
                            .as_str()
                            .is_none_or(|token| token == selected.token),
                    "Select the middleware source again"
                );
            }
        }
        payload["rate"] = json!(selected.rate);
        payload["channels"] = json!(selected.channels);
        payload["start"] = json!(0);
        let name = selected
            .path
            .file_stem()
            .and_then(|name| name.to_str())
            .context("Invalid audio filename")?;
        let output = stage_publish(
            &active.directory,
            name,
            |writer| {
                host_mix(
                    catalog,
                    payload,
                    24,
                    Some((&selected.token, &selected.path)),
                    86_400.0,
                    writer,
                )?;
                Ok(())
            },
            || active.verify_selection(selected),
        )?;
        Ok(
            json!({"status":"file_delivered","path":output["path"],"name":output["name"],"registration":"pending"}),
        )
    }

    fn restore(&self, backup: &str) -> Result<Value> {
        let mut active = self
            .active
            .lock()
            .map_err(|_| anyhow::anyhow!("Middleware state unavailable"))?;
        let result = wwise::restore(&self.library, backup)?;
        if let Some(Workspace::Wwise(workspace)) = active.as_mut() {
            workspace.clear_selection();
        }
        Ok(result)
    }
}

impl FolderWorkspace {
    fn public(&self) -> Result<Value> {
        let path = display_path(&self.project)?;
        Ok(json!({"id":path,"path":path,"name":self.project.file_stem()}))
    }

    fn verify(&self) -> Result<()> {
        available(&self.project, false)?;
        available(&self.directory, true)?;
        ensure!(
            identity(&self.project)? == self.project_id
                && identity(&self.directory)? == self.directory_id,
            "The project or media directory has been replaced"
        );
        Ok(())
    }

    fn verify_selection(&self, selection: &Selection) -> Result<()> {
        self.verify()?;
        available(&selection.path, false)?;
        ensure!(
            selection.path.starts_with(&self.directory)
                && fingerprint(&selection.path)? == selection.key
                && identity(&selection.path)? == selection.identity,
            "The source changed; select it again"
        );
        Ok(())
    }
}

fn pick(payload: &Value, key: &str, directory: bool) -> Result<PathBuf> {
    let path = payload[key]
        .as_str()
        .map(Path::new)
        .filter(|path| path.is_absolute())
        .context("Choose an absolute project or media path")?;
    let path = path.canonicalize()?;
    available(&path, directory)?;
    Ok(path)
}

fn sources(root: &Path, formats: &[&str]) -> Result<(Vec<PathBuf>, bool)> {
    let mut directories = vec![root.to_owned()];
    let mut files = Vec::new();
    let mut entries = 0;
    while let Some(directory) = directories.pop() {
        for item in fs::read_dir(directory)? {
            entries += 1;
            if entries > MAX_ENTRIES || files.len() >= MAX_SOURCES {
                return Ok((files, true));
            }
            let item = item?;
            if item.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let kind = item.file_type()?;
            let path = item.path();
            if kind.is_dir() && path.canonicalize().is_ok_and(|canonical| canonical == path) {
                directories.push(path);
            } else if kind.is_file()
                && path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        formats
                            .iter()
                            .any(|format| extension.eq_ignore_ascii_case(format))
                    })
            {
                files.push(path);
            }
        }
    }
    Ok((files, false))
}
