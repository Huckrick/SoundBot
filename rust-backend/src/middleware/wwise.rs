// SPDX-License-Identifier: GPL-3.0-or-later

use super::waapi::Client;
use super::*;
use crate::library::{Library, json_query};
use crate::sqlite::Parameter::Text;
use sha2::{Digest, Sha256};
use std::io::Read;

const SOURCE_FIELDS: &[&str] = &[
    "id",
    "name",
    "type",
    "path",
    "parent",
    "originalWavFilePath",
];
const COLORS: &[&str] = &[
    "", "#373ec8", "#1a55cb", "#086868", "#186d18", "#56730d", "#787211", "#795815", "#78440d",
    "#72392c", "#892424", "#7d267d", "#732b97", "#5937ae", "#6b6fc2", "#6383c5", "#438989",
    "#539353", "#80983e", "#a09827", "#ab7a42", "#ae7a42", "#ae6656", "#b95b5b", "#aa505b",
    "#9b56bd", "#8760e2",
];

#[derive(Clone)]
struct NewDestination {
    id: String,
    name: String,
    path: String,
}

pub(super) struct Workspace {
    url: String,
    project: Value,
    containers: HashMap<String, NewDestination>,
    selected: Option<Selected>,
}

enum Selected {
    Replace {
        audio: Selection,
        asset: String,
        parent: String,
        digest: String,
        bits: u8,
    },
    NewAudio {
        token: String,
        destination: NewDestination,
        rate: u32,
        channels: u16,
        bits: u8,
    },
}

fn load_details(client: &mut Client) -> Result<(Value, HashMap<String, NewDestination>, Value)> {
    let project = project(client)?;
    let sounds = sounds(client, true)?;
    let rows = client.objects("$ from type AudioFileSource", SOURCE_FIELDS)?;
    let mut surfaces = Vec::new();
    let mut nodes = HashMap::new();
    let mut containers = HashMap::new();
    let mut roots = std::collections::BTreeSet::new();
    for row in &rows {
        let Some(sound) = sounds.get(parent(row).unwrap_or_default()) else {
            continue;
        };
        if row["originalWavFilePath"]
            .as_str()
            .is_none_or(str::is_empty)
        {
            continue;
        }
        let Some(path) = row["path"].as_str() else {
            continue;
        };
        if let Some(root) = path
            .strip_prefix('\\')
            .and_then(|path| path.split('\\').next())
            && !root.contains('"')
        {
            roots.insert(root.to_owned());
        }
        let color = color(sound);
        surfaces.push(json!({"id":row["id"],"name":row["name"],"path":path,"type":"AudioFileSource","color":color}));
        if let Some(path) = sound["path"].as_str() {
            nodes.insert(
                path.to_owned(),
                json!({"id":sound["id"],"type":"Sound","color":color}),
            );
        }
    }
    if roots.is_empty() {
        roots.extend([
            "Actor-Mixer Hierarchy".to_owned(),
            "Containers".to_owned(),
        ]);
    }
    for root in roots {
        let query = format!("$ from object \"\\{root}\" select this, descendants");
        let result = client
            .objects(&query, &["id", "name", "type", "path", "@@Color", "@Color"])
            .or_else(|_| client.objects(&query, &["id", "name", "type", "path", "@@Color"]))
            .or_else(|_| client.objects(&query, &["id", "name", "type", "path", "@Color"]))
            .or_else(|_| client.objects(&query, &["id", "name", "type", "path"]));
        for item in result.unwrap_or_default() {
            let (Some(path), Some(kind)) = (item["path"].as_str(), item["type"].as_str()) else {
                continue;
            };
            let visible = matches!(
                kind,
                "PhysicalFolder"
                    | "WorkUnit"
                    | "Folder"
                    | "ActorMixer"
                    | "RandomSequenceContainer"
                    | "SwitchContainer"
                    | "BlendContainer"
                    | "Container"
            );
            if !visible
                && !nodes.contains_key(path)
                && path.bytes().filter(|byte| *byte == b'\\').count() != 1
            {
                continue;
            }
            let color = color(&item).map(str::to_owned).or_else(|| {
                nodes
                    .get(path)
                    .and_then(|prior| prior["color"].as_str())
                    .map(str::to_owned)
            });
            nodes.insert(
                path.to_owned(),
                json!({"id":item["id"],"name":item["name"],"type":kind,"color":color}),
            );
            // Allow creating and importing brand-new Sound SFX objects directly under
            // any Wwise hierarchy container / WorkUnit / Folder / Actor-Mixer.
            let can_import_child = matches!(
                kind,
                "WorkUnit"
                    | "Folder"
                    | "ActorMixer"
                    | "RandomSequenceContainer"
                    | "SwitchContainer"
                    | "BlendContainer"
                    | "Container"
            );
            if can_import_child
                && let Some(object_id) = item["id"].as_str().filter(|v| !v.is_empty())
            {
                let dest_key = format!("new:{object_id}");
                let leaf = item["name"]
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .or_else(|| path.rsplit('\\').find(|seg| !seg.is_empty()))
                    .unwrap_or("Wwise");
                if !containers.contains_key(&dest_key) {
                    containers.insert(
                        dest_key.clone(),
                        NewDestination {
                            id: object_id.to_owned(),
                            name: leaf.to_owned(),
                            path: path.to_owned(),
                        },
                    );
                    surfaces.push(json!({
                        "id": dest_key,
                        "name": leaf,
                        "path": path,
                        "workUnitId": object_id,
                        "workUnitPath": path,
                        "parentType": kind,
                        "new": true
                    }));
                }
            }
        }
    }
    let details = json!({"host":"wwise","delivery":"replace","project":project,"sources":surfaces,"objects":nodes,"write":true});
    Ok((project, containers, details))
}

impl Workspace {
    pub fn connect(payload: &Value) -> Result<(Self, Value)> {
        let url = payload["url"]
            .as_str()
            .unwrap_or("ws://127.0.0.1:8080/waapi");
        let mut client = Client::open(url)?;
        let (project, containers, details) = load_details(&mut client)?;
        Ok((
            Self {
                url: url.to_owned(),
                project,
                containers,
                selected: None,
            },
            details,
        ))
    }

    pub fn refresh(&mut self) -> Result<Value> {
        let mut client = Client::open(&self.url)?;
        let (project, containers, details) = load_details(&mut client)?;
        self.project = project;
        self.containers = containers;
        Ok(details)
    }

    pub fn select(&mut self, library: &Library, asset: &str) -> Result<Value> {
        if let Some(dest) = self.containers.get(asset).cloned() {
            let mut client = Client::open(&self.url)?;
            let current = project(&mut client)?;
            ensure!(
                current["path"] == self.project["path"] && current["id"] == self.project["id"],
                "Wwise project changed"
            );
            let token = id();
            let rate = 48_000;
            let channels = 2;
            let bits = 24;
            self.selected = Some(Selected::NewAudio {
                token: token.clone(),
                destination: dest.clone(),
                rate,
                channels,
                bits,
            });
            return Ok(json!({
                "token": token,
                "name": dest.name,
                "project": self.project,
                "host": "wwise",
                "delivery": "wwise_new",
                "parent_id": dest.id,
                "parent_path": dest.path,
                "duration": 0.0,
                "sample_rate": rate,
                "channels": channels,
                "bits": bits,
                "library_reference": false
            }));
        }
        let mut client = Client::open(&self.url)?;
        let (row, path) = binding(&mut client, &self.project, asset, false)?;
        let parent = parent(&row)
            .context("Wwise source has no parent")?
            .to_owned();
        let (rate, channels, bits, duration) = inspect(&path, false)?;
        let digest = digest(&path)?;
        let token = id();
        let selection = Selection {
            token: token.clone(),
            identity: identity(&path)?,
            key: fingerprint(&path)?,
            path,
            duration,
            rate,
            channels,
            _lease: None,
        };
        let reference = !library
            .connect()?
            .query(
                "SELECT file_uuid FROM files WHERE canonical_path=? LIMIT 1",
                &[Text(&crate::library::path_key(&selection.path)?)],
            )?
            .is_empty();
        self.selected = Some(Selected::Replace {
            audio: selection,
            asset: asset.to_owned(),
            parent,
            digest,
            bits,
        });
        Ok(
            json!({"token":token,"name":row["name"],"project":self.project,"host":"wwise","delivery":"replace",
            "duration":duration,"sample_rate":rate,"channels":channels,"bits":bits,"library_reference":reference}),
        )
    }

    pub fn clear_selection(&mut self) {
        self.selected = None;
    }

    pub fn selected(&self) -> Result<Option<Selection>> {
        let Some(Selected::Replace { audio: source, .. }) = self.selected.as_ref() else {
            return Ok(None);
        };
        available(&source.path, false)?;
        ensure!(
            identity(&source.path)? == source.identity && fingerprint(&source.path)? == source.key,
            "The Wwise original changed; select it again"
        );
        Ok(Some(source.clone()))
    }

    pub fn deliver(
        &mut self,
        library: &Library,
        catalog: &Catalog,
        mut payload: Value,
    ) -> Result<Value> {
        let is_new = matches!(
            self.selected.as_ref(),
            Some(Selected::NewAudio { token, .. }) if payload["token"] == *token
        );
        if is_new {
            let Some(Selected::NewAudio {
                destination,
                rate,
                channels,
                bits,
                ..
            }) = self.selected.as_ref().map(|s| match s {
                Selected::NewAudio {
                    token,
                    destination,
                    rate,
                    channels,
                    bits,
                } => Selected::NewAudio {
                    token: token.clone(),
                    destination: destination.clone(),
                    rate: *rate,
                    channels: *channels,
                    bits: *bits,
                },
                Selected::Replace { .. } => unreachable!(),
            })
            else {
                unreachable!()
            };
            let raw_name = payload["delivery_name"]
                .as_str()
                .unwrap_or("SoundBot_SFX")
                .trim();
            let clean_name: String = raw_name
                .chars()
                .filter(|ch| !ch.is_control() && !matches!(ch, '\\' | '/' | '<' | '>' | ':' | '*' | '?' | '"' | '|'))
                .take(120)
                .collect();
            let asset_name = if clean_name.trim().is_empty() {
                "SoundBot_SFX".to_owned()
            } else {
                clean_name.trim().to_owned()
            };
            let mut client = Client::open(&self.url)?;
            let current = project(&mut client)?;
            ensure!(
                current["path"] == self.project["path"] && current["id"] == self.project["id"],
                "Wwise project changed"
            );
            payload["rate"] = json!(rate);
            payload["channels"] = json!(channels);
            payload["start"] = json!(0);
            let import_root = backup_directory(library)?.with_file_name("wwise-imports");
            fs::create_dir_all(&import_root)?;
            let staged_path = import_root.join(format!("{asset_name}-{}.wav", id()));
            let _cleanup = TempImportFile(staged_path.clone());
            let mut writer = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&staged_path)?;
            host_mix(catalog, payload, bits, None, 86_400.0, &mut writer)?;
            writer.sync_all()?;
            drop(writer);
            let audio_file = display_path(&staged_path)?;
            let parent_path = destination.path.trim_end_matches('\\');
            let object_path = format!("{parent_path}\\<Sound SFX>{asset_name}");
            let imported = client.call(
                "ak.wwise.core.audio.import",
                json!({"return": ["id", "name", "path", "type"]}),
                json!({
                    "importOperation": "createNew",
                    "default": { "importLanguage": "SFX" },
                    "imports": [{
                        "audioFile": audio_file,
                        "objectPath": object_path
                    }]
                }),
            )?;
            let created = imported["objects"]
                .as_array()
                .and_then(|list| list.first())
                .cloned()
                .unwrap_or_else(|| json!({"name": asset_name, "path": object_path}));
            let (project, containers, details) = load_details(&mut client)?;
            self.project = project;
            self.containers = containers;
            self.selected = None;
            return Ok(json!({
                "status": "source_imported",
                "name": created["name"].as_str().unwrap_or(&asset_name),
                "object_id": created["id"],
                "path": created["path"].as_str().unwrap_or(&object_path),
                "connection": details
            }));
        }

        let Some(Selected::Replace {
            audio,
            asset,
            parent: selected_parent,
            digest: selected_digest,
            bits: selected_bits,
        }) = self.selected.as_ref().filter(|selected| {
            matches!(selected, Selected::Replace { audio, .. } if payload["token"] == audio.token)
        })
        else {
            anyhow::bail!("Select the Wwise source again");
        };
        let mut client = Client::open(&self.url)?;
        let verify = |client: &mut Client| -> Result<()> {
            let (row, path) = binding(client, &self.project, asset, true)?;
            ensure!(
                path == audio.path && parent(&row) == Some(selected_parent.as_str()),
                "Wwise source binding changed"
            );
            Ok(())
        };
        verify(&mut client)?;
        inspect(&audio.path, true)?;
        ensure!(
            digest(&audio.path)? == *selected_digest,
            "The Wwise original changed; select it again"
        );
        payload["rate"] = json!(audio.rate);
        payload["channels"] = json!(audio.channels);
        payload["start"] = json!(0);
        let stage = Staged::next(&audio.path)?;
        let mut writer = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&stage.0)?;
        host_mix(
            catalog,
            payload,
            *selected_bits,
            Some((&audio.token, &audio.path)),
            86_400.0,
            &mut writer,
        )?;
        writer.sync_all()?;
        drop(writer);
        verify(&mut client)?;
        inspect(&audio.path, true)?;
        let backup_root = backup_directory(library)?;
        let id = id();
        let backup = backup_root.join(format!("{id}.wav"));
        private_copy(&audio.path, &backup)?;
        let after = digest(&stage.0)?;
        if digest(&backup)? != *selected_digest || digest(&audio.path)? != *selected_digest {
            let _ = fs::remove_file(&backup);
            anyhow::bail!("The Wwise original changed during rendering");
        }
        let db = library.connect()?;
        initialize(&db)?;
        let target = display_path(&audio.path)?;
        let stage_name = display_path(&stage.0)?;
        let backup_name = display_path(&backup)?;
        let before = selected_digest;
        fs::set_permissions(&stage.0, fs::metadata(&audio.path)?.permissions())?;
        db.query(
            "INSERT INTO render_files(path,state,target,before_hash,after_hash,backup)
            VALUES(?,'replacing',?,?,?,?)",
            &[
                Text(&stage_name),
                Text(&target),
                Text(before),
                Text(&after),
                Text(&backup_name),
            ],
        )?;
        let commit = (|| {
            ensure!(
                digest(&audio.path)? == *before,
                "The Wwise original changed before writeback"
            );
            replace_file(&stage.0, &audio.path)?;
            verify(&mut client)?;
            ensure!(
                digest(&audio.path)? == after,
                "The Wwise original changed after writeback"
            );
            db.transaction(|| {
                db.query("INSERT INTO wwise_backups(id,target,backup,before_hash,after_hash) VALUES(?,?,?,?,?)",
                    &[Text(&id),Text(&target),Text(&backup_name),Text(before),Text(&after)])?;
                db.query("DELETE FROM render_files WHERE path=?",&[Text(&stage_name)])?;
                Ok(())
            })
        })();
        if let Err(error) = commit {
            let target_path = audio.path.clone();
            let before_hash = before.clone();
            self.selected = None;
            if let Err(rollback_error) =
                recover_row(&db, &stage.0, &target_path, &backup, &before_hash, &after)
            {
                eprintln!(
                    "Wwise writeback rollback failed after commit error ({error:#}): {rollback_error:#}"
                );
            }
            return Err(error);
        }
        self.selected = None;
        Ok(json!({"status":"source_updated","conversion":"unverified","backup_id":id}))
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|value| !value.is_empty())
        .with_context(|| format!("Missing Wwise {key}"))
}

fn project(client: &mut Client) -> Result<Value> {
    let projects = client.objects("$ from type Project", &["id", "filePath", "name"])?;
    ensure!(projects.len() == 1, "Open a Wwise project first");
    let row = &projects[0];
    let path = Path::new(text(row, "filePath")?);
    ensure!(
        path.is_absolute()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("wproj"))
            && path.is_file(),
        "Cannot verify the Wwise project path"
    );
    let path = path.canonicalize()?;
    Ok(json!({"id":text(row,"id")?,"path":display_path(&path)?,
        "name":row["name"].as_str().or_else(||path.file_stem().and_then(|name|name.to_str())).unwrap_or("Wwise")}))
}

fn sounds(client: &mut Client, colors: bool) -> Result<HashMap<String, Value>> {
    let query = "$ from type Sound";
    let plain = ["id", "path", "@IsVoice"];
    let read = if colors {
        client
            .objects(query, &["id", "path", "@IsVoice", "@@Color"])
            .or_else(|_| client.objects(query, &plain))
    } else {
        client.objects(query, &plain)
    }?;
    Ok(read
        .into_iter()
        .filter_map(|row| {
            let id = row["id"].as_str()?.to_owned();
            (row["@IsVoice"] == false).then_some((id, row))
        })
        .collect())
}

fn parent(row: &Value) -> Option<&str> {
    row["parent"]
        .as_str()
        .or_else(|| row["parent"]["id"].as_str())
}

fn color(row: &Value) -> Option<&'static str> {
    ["@@Color", "@Color"]
        .iter()
        .filter_map(|key| row[key].as_u64())
        .filter(|index| *index > 0)
        .find_map(|index| COLORS.get(index as usize).copied())
}

fn binding(
    client: &mut Client,
    expected: &Value,
    asset: &str,
    writing: bool,
) -> Result<(Value, PathBuf)> {
    let current = project(client)?;
    ensure!(
        current["path"] == expected["path"] && current["id"] == expected["id"],
        "Wwise project changed"
    );
    let rows = client.objects("$ from type AudioFileSource", SOURCE_FIELDS)?;
    let row = rows
        .iter()
        .find(|row| row["id"] == asset)
        .context("The Wwise source is unavailable")?;
    ensure!(
        sounds(client, false)?.contains_key(parent(row).unwrap_or_default()),
        "Choose a Wwise Sound SFX source"
    );
    let original = Path::new(text(row, "originalWavFilePath")?);
    ensure!(
        original.is_absolute()
            && original
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
            && original.symlink_metadata()?.is_file(),
        "Choose an existing WAV original"
    );
    let path = original.canonicalize()?;
    let root = Path::new(text(&current, "path")?)
        .parent()
        .context("Invalid project path")?
        .join("Originals")
        .canonicalize()?;
    ensure!(path.starts_with(&root), "Wwise source is outside Originals");
    if writing {
        let normalized = crate::search_text::fold(&path.to_string_lossy());
        for other in rows.iter().filter(|other| other["id"] != asset) {
            let Some(other) = other["originalWavFilePath"].as_str() else {
                continue;
            };
            if Path::new(other)
                .canonicalize()
                .is_ok_and(|path| crate::search_text::fold(&path.to_string_lossy()) == normalized)
            {
                anyhow::bail!("More than one Wwise source references this original");
            }
        }
    }
    Ok((row.clone(), path))
}

fn inspect(path: &Path, writing: bool) -> Result<(u32, u16, u8, f64)> {
    let mut wave = crate::wave::Wave::open(path)?;
    let (format, data) = wave.pcm()?;
    let bits = (format.sample.width() * 8) as u8;
    ensure!(
        wave.complete
            && matches!(format.channels, 1 | 2)
            && matches!(bits, 16 | 24)
            && data.size > 0,
        "Wwise requires mono or stereo 16/24-bit PCM WAV"
    );
    if writing {
        let metadata = path.metadata()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(
                metadata.nlink() == 1 && metadata.mode() & 0o200 != 0,
                "The Wwise original is shared or read-only"
            );
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Storage::FileSystem::{
                BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
            };
            let file = fs::File::open(path)?;
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            ensure!(
                unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0
                    && info.nNumberOfLinks == 1,
                "The Wwise original is shared or read-only"
            );
        }
        ensure!(
            !metadata.permissions().readonly()
                && !wave
                    .chunks
                    .iter()
                    .any(|chunk| matches!(&chunk.id, b"cue " | b"smpl" | b"plst" | b"acid")),
            "The Wwise original is protected or has timeline markers"
        );
    }
    Ok((
        format.rate,
        format.channels as u16,
        bits,
        (data.size / format.frame_bytes() as u64) as f64 / f64::from(format.rate),
    ))
}

fn digest(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 128 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(format!("{:x}", hash.finalize()));
        }
        hash.update(&buffer[..count]);
    }
}

fn private_copy(from: &Path, to: &Path) -> Result<()> {
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut output = options.open(to)?;
    std::io::copy(&mut fs::File::open(from)?, &mut output)?;
    output.sync_all()?;
    Ok(())
}

struct Staged(PathBuf);
impl Staged {
    fn next(target: &Path) -> Result<Self> {
        Ok(Self(
            target
                .parent()
                .context("Invalid Wwise target")?
                .join(format!(".soundbot-{}.wav.part", id())),
        ))
    }
}
impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

struct TempImportFile(PathBuf);
impl Drop for TempImportFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn backup_directory(library: &Library) -> Result<PathBuf> {
    let profile = library
        .database()
        .parent()
        .and_then(Path::parent)
        .context("Missing profile")?
        .canonicalize()?;
    let root = profile.join("wwise-backups");
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&root)?;
    ensure!(
        root.symlink_metadata()?.is_dir() && root.canonicalize()? == root,
        "Invalid Wwise backup directory"
    );
    Ok(root)
}

fn initialize(db: &crate::sqlite::Connection) -> Result<()> {
    db.exec("CREATE TABLE IF NOT EXISTS render_files(path TEXT PRIMARY KEY,state TEXT NOT NULL,target TEXT,before_hash TEXT,after_hash TEXT,backup TEXT);
        CREATE TABLE IF NOT EXISTS wwise_backups(id TEXT PRIMARY KEY,target TEXT NOT NULL,backup TEXT NOT NULL,before_hash TEXT NOT NULL,
            after_hash TEXT NOT NULL,created_at TEXT DEFAULT CURRENT_TIMESTAMP)")
}

fn restore_bytes(target: &Path, backup: &Path, before: &str, expected: &str) -> Result<()> {
    ensure!(
        target.symlink_metadata()?.is_file()
            && backup.symlink_metadata()?.is_file()
            && digest(backup)? == before,
        "The Wwise backup is unavailable or changed"
    );
    ensure!(
        digest(target)? == expected,
        "The Wwise original was modified by another process"
    );
    let stage = Staged::next(target)?;
    private_copy(backup, &stage.0)?;
    fs::set_permissions(&stage.0, fs::metadata(target)?.permissions())?;
    ensure!(
        digest(target)? == expected && target.symlink_metadata()?.is_file(),
        "The Wwise original changed before restore"
    );
    replace_file(&stage.0, target)?;
    Ok(())
}

fn replace_file(from: &Path, to: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        for attempt in 0..5 {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(error)
                    if attempt < 4
                        && matches!(
                            error.kind(),
                            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ResourceBusy
                        ) =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(50 * (attempt + 1)));
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
    fs::rename(from, to)?;
    Ok(())
}

fn recover_row(
    db: &crate::sqlite::Connection,
    stage: &Path,
    target: &Path,
    backup: &Path,
    before: &str,
    after: &str,
) -> Result<()> {
    let present = digest(target)?;
    if present == after {
        restore_bytes(target, backup, before, after)?;
    } else {
        ensure!(
            present == before,
            "A Wwise original was changed externally; backup retained"
        );
    }
    db.query(
        "DELETE FROM render_files WHERE path=?",
        &[Text(&display_path(stage)?)],
    )?;
    if stage.symlink_metadata().is_ok_and(|info| info.is_file()) {
        fs::remove_file(stage)?;
    }
    if backup.symlink_metadata().is_ok_and(|info| info.is_file()) {
        fs::remove_file(backup)?;
    }
    Ok(())
}

pub(super) fn recover(library: &Library) -> Result<()> {
    let db = library.connect()?;
    if db
        .query(
            "SELECT name FROM sqlite_schema WHERE name='render_files'",
            &[],
        )?
        .is_empty()
    {
        return Ok(());
    }
    let rows=json_query(&db,"SELECT json_object('path',path,'target',target,'backup',backup,'before',before_hash,'after',after_hash)
        FROM render_files WHERE state='replacing'",&[])?;
    if rows.is_empty() {
        return Ok(());
    }
    let root = backup_directory(library)?;
    for row in rows {
        let stage = Path::new(text(&row, "path")?);
        let target = Path::new(text(&row, "target")?);
        let backup = Path::new(text(&row, "backup")?);
        if stage.parent() != target.parent()
            || !stage
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.strip_prefix(".soundbot-")
                        .and_then(|name| name.strip_suffix(".wav.part"))
                        .is_some_and(|id| crate::automation_security::valid_hex(id, 32))
                })
            || backup.parent() != Some(root.as_path())
        {
            continue;
        }
        if let Err(error) = recover_row(
            &db,
            stage,
            target,
            backup,
            text(&row, "before")?,
            text(&row, "after")?,
        ) {
            eprintln!("Wwise writeback recovery retained an original and backup: {error:#}");
        }
    }
    Ok(())
}

pub(super) fn restore(library: &Library, id: &str) -> Result<Value> {
    let db = library.connect()?;
    initialize(&db)?;
    let item=json_query(&db,"SELECT json_object('target',target,'backup',backup,'before',before_hash,'after',after_hash)
        FROM wwise_backups WHERE id=?",&[Text(id)])?.pop().context("Wwise backup not found")?;
    let backup = Path::new(text(&item, "backup")?);
    ensure!(
        backup.canonicalize()?.parent() == Some(backup_directory(library)?.as_path()),
        "Invalid Wwise backup path"
    );
    restore_bytes(
        Path::new(text(&item, "target")?),
        backup,
        text(&item, "before")?,
        text(&item, "after")?,
    )?;
    Ok(json!({"restored":true}))
}
