// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use anyhow::bail;
use futures_util::StreamExt;
use http_body_util::{BodyExt, Full, Limited, StreamBody, combinators::UnsyncBoxBody};
use hyper::{
    Request, Response,
    body::{Bytes, Frame, Incoming},
    header,
};
use hyper_util::rt::TokioIo;
use sha2::{Digest, Sha256};
use tokio::{io::AsyncWriteExt, net::TcpStream, time::timeout};

const AUDIO_READ_LIMIT: u64 = 256 * 1024 * 1024;
const AUDIO_WRITE_LIMIT: u64 = 64 * 1024 * 1024;
type Body = UnsyncBoxBody<Bytes, std::io::Error>;

pub(super) struct Workspace {
    endpoint: String,
    token: String,
    project: Value,
    targets: Vec<Value>,
    objects: Value,
    banks: Vec<Value>,
    readable: bool,
    writable: bool,
    selected: Option<(String, Value, Option<Selection>)>,
}

impl Workspace {
    pub(super) fn connect(
        profile: Option<&Path>,
        payload: &Value,
        previous: Option<&Self>,
    ) -> Result<(Self, Value)> {
        let session = tokio::runtime::Handle::current().block_on(async {
            let token = payload["access_token"].as_str().unwrap_or_default();
            if !token.is_empty() {
                Self::open(payload["url"].as_str().unwrap_or_default(), token).await
            } else if let Some(previous) = previous {
                match Self::open(&previous.endpoint, &previous.token).await {
                    Err(error)
                        if matches!(
                            error.to_string().as_str(),
                            "SESSION_REVOKED" | "AAPI_CONNECTION_FAILED"
                        ) =>
                    {
                        Self::connect_local(profile).await
                    }
                    result => result,
                }
            } else {
                Self::connect_local(profile).await
            }
        })?;
        let details = session.details()?;
        Ok((session, details))
    }

    fn details(&self) -> Result<Value> {
        Ok(json!({"host":"audiomesh","project":self.public()?,
            "sources":self.targets,"objects":self.objects,"banks":self.banks,
            "write":self.writable,"endpoint":self.endpoint}))
    }

    pub(super) fn refresh_details(&mut self) -> Result<Value> {
        tokio::runtime::Handle::current().block_on(self.refresh_with_retry())?;
        self.details()
    }

    async fn open(endpoint: &str, token: &str) -> Result<Self> {
        port(endpoint)?;
        ensure!(
            crate::automation_security::valid_hex(token, 64),
            "AAPI_INVALID_CONNECTION"
        );
        let mut workspace = Self {
            endpoint: endpoint.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            project: Value::Null,
            targets: Vec::new(),
            objects: Value::Null,
            banks: Vec::new(),
            readable: false,
            writable: false,
            selected: None,
        };
        workspace.discover().await?;
        workspace.refresh_with_retry().await?;
        Ok(workspace)
    }

    async fn discover(&mut self) -> Result<()> {
        let info = self.rpc("api.discover", json!({})).await?;
        ensure!(info["version"] == 1, "AAPI_VERSION_UNSUPPORTED");
        self.readable = info["mediaRead"] == "/aapi/v1/media/read";
        self.writable = info["write"] == true;
        Ok(())
    }

    async fn refresh_with_retry(&mut self) -> Result<()> {
        // Studio can edit the draft while the client is reading its pages.
        for attempt in 0..3 {
            match self.refresh().await {
                Err(error) if attempt < 2 && error.to_string() == "STALE_REVISION" => continue,
                result => return result,
            }
        }
        unreachable!("retry loop always returns")
    }

    async fn refresh(&mut self) -> Result<()> {
        if !self.project.is_null() {
            // Re-check capabilities so write/read permission changes in Studio take effect.
            self.discover().await?;
        }
        let project = if self.project.is_null() {
            self.rpc("project.get", json!({})).await?
        } else {
            self.current().await?
        };
        let revision = project["revision"]
            .as_u64()
            .context("AAPI_INVALID_RESPONSE")?;
        let units = self.objects("workUnits", revision).await?;
        let assets = self.objects("assets", revision).await?;
        let banks = self.objects("banks", revision).await?;
        self.set_targets(project, units, assets, banks)
    }

    fn set_targets(
        &mut self,
        project: Value,
        units: Vec<Value>,
        assets: Vec<Value>,
        banks: Vec<Value>,
    ) -> Result<()> {
        let mut targets = Vec::new();
        let mut objects = serde_json::Map::new();
        let mut names = HashMap::new();
        let mut membership = HashMap::new();
        for unit in &units {
            let id = text(unit, "uuid")?;
            let label = text(unit, "name")?.replace('/', "／");
            let path = unique_branch(&objects, &label);
            objects.insert(
                path.clone(),
                json!({"id":id,"name":label,"type":"WorkUnit"}),
            );
            targets.push(json!({"id":format!("new:{id}"),"name":label,
                "path":format!("{path}/{label}"),"new":true,"workUnitId":id,"workUnitPath":path}));
            names.insert(id, path);
            for object in unit["object"]["objects"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                membership.entry(object).or_insert(id);
            }
        }
        if names.is_empty() {
            let name = text(&project, "name")?.replace('/', "／");
            targets.push(json!({"id":"new","name":name,"path":name,"new":true}));
        }
        let unassigned = unique_branch(&objects, "未归类对象");
        for asset in assets {
            let data = &asset["object"];
            if !matches!(data["channels"].as_u64(), Some(1 | 2)) {
                continue;
            }
            let name = text(&asset, "name")?.replace('/', "／");
            let id = text(&asset, "uuid")?;
            let unit_id = asset["workUnitId"]
                .as_str()
                .or_else(|| membership.get(id).copied());
            let unit = unit_id.and_then(|id| names.get(id));
            let branch = unit.unwrap_or(&unassigned);
            if unit.is_none() {
                objects.entry(unassigned.clone()).or_insert_with(|| {
                    json!({
                        "id":"aapi-unassigned","name":"未归类对象","type":"Folder","unassigned":true
                    })
                });
            }
            targets.push(json!({"id":id,"name":name,"path":format!("{branch}/{name}"),"new":false,"assetId":id,"workUnitId":unit_id,
                "hash":data["sourceHash"],
                "rate":data["sampleRateHz"],"channels":data["channels"]}));
        }
        self.banks = banks
            .iter()
            .map(|bank| json!({"id":bank["uuid"],"name":bank["name"]}))
            .collect();
        self.project = project;
        self.targets = targets;
        self.objects = Value::Object(objects);
        Ok(())
    }

    fn public(&self) -> Result<Value> {
        Ok(json!({"id":text(&self.project,"projectId")?,"name":text(&self.project,"name")?}))
    }

    async fn connect_local(profile: Option<&Path>) -> Result<Self> {
        let registry = registry()?;
        let info = registry
            .symlink_metadata()
            .context("AAPI_STUDIO_UNAVAILABLE")?;
        ensure!(info.is_dir(), "AAPI_STUDIO_UNAVAILABLE");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(
                info.uid() == unsafe { libc::geteuid() } && info.mode() & 0o077 == 0,
                "AAPI_STUDIO_UNAVAILABLE"
            );
        }
        let mut instances = Vec::new();
        for entry in fs::read_dir(registry)?.take(4096) {
            let entry = entry?;
            let path = entry.path();
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if path.extension().is_none_or(|extension| extension != "json")
                || uuid::Uuid::parse_str(stem).is_err()
            {
                continue;
            }
            let info = path.symlink_metadata()?;
            if info.is_file() && info.len() <= 1024 {
                instances.push((info.modified()?, path));
            }
        }
        instances.sort_by(|left, right| right.cmp(left));
        let client_id = local_client_id(profile);
        for (_, path) in instances.into_iter().take(32) {
            let Ok(entry) = crate::automation_security::read(&path) else {
                continue;
            };
            let Ok(endpoint) = text(&entry, "endpoint") else {
                continue;
            };
            let Ok(credential) = text(&entry, "registrationToken") else {
                continue;
            };
            let Ok(session) = text(&entry, "sessionId") else {
                continue;
            };
            if entry["version"] != 1
                || path.file_stem().and_then(|stem| stem.to_str()) != Some(session)
                || port(endpoint).is_err()
                || !crate::automation_security::valid_hex(credential, 64)
            {
                continue;
            }
            let result = request_json(
                endpoint,
                credential,
                "connect",
                json!({"sessionId":session,"clientId":client_id,
                "label":"SoundBot","write":true}),
                2,
            )
            .await;
            let grant = match result {
                Ok(grant) => grant,
                Err(error) if error.to_string() == "AAPI_ACCESS_REVOKED" => return Err(error),
                Err(_) => continue,
            };
            let connected = Self::open(endpoint, text(&grant, "token")?).await?;
            ensure!(connected.project["sessionId"] == session, "SESSION_REVOKED");
            return Ok(connected);
        }
        bail!("AAPI_STUDIO_UNAVAILABLE")
    }

    async fn current(&self) -> Result<Value> {
        let current = self.rpc("project.get", json!({})).await?;
        ensure!(
            current["sessionId"] == self.project["sessionId"]
                && current["projectId"] == self.project["projectId"],
            "SESSION_REVOKED"
        );
        Ok(current)
    }

    async fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        let id = id();
        let response = request_json(
            &self.endpoint,
            &self.token,
            "rpc",
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
            35,
        )
        .await?;
        ensure!(
            response["id"] == id && response.get("result").is_some(),
            "AAPI_INVALID_RESPONSE"
        );
        Ok(response["result"].clone())
    }

    async fn objects(&self, kind: &str, revision: u64) -> Result<Vec<Value>> {
        let mut result = Vec::new();
        let mut cursors = std::collections::HashSet::new();
        let mut params = json!({"kind":kind,"limit":100});
        loop {
            let page = self.rpc("object.list", params.clone()).await?;
            ensure!(page["revision"] == revision, "STALE_REVISION");
            result.extend(
                page["items"]
                    .as_array()
                    .context("AAPI_INVALID_RESPONSE")?
                    .iter()
                    .cloned(),
            );
            ensure!(result.len() <= 20_000, "AAPI_OBJECT_LIMIT");
            let Some(cursor) = next_cursor(&page, revision, &mut cursors)? else {
                return Ok(result);
            };
            params["cursor"] = cursor;
        }
    }

    pub(super) fn select(&mut self, source: &str) -> Result<Value> {
        let runtime = tokio::runtime::Handle::current();
        let mut refreshed = false;
        let mut target = self
            .targets
            .iter()
            .find(|target| target["id"] == source)
            .cloned();
        if target.is_none() {
            runtime.block_on(self.refresh_with_retry())?;
            refreshed = true;
            target = self
                .targets
                .iter()
                .find(|target| target["id"] == source)
                .cloned();
        }
        let mut target = target.context("OBJECT_NOT_FOUND")?;
        let token = id();
        let selection = if target["new"] == true {
            None
        } else {
            match runtime.block_on(self.read_source(&target, &token)) {
                Ok(selection) => Some(selection),
                Err(error) if !refreshed && error.to_string() == "SOURCE_HASH_MISMATCH" => {
                    runtime.block_on(self.refresh_with_retry())?;
                    refreshed = true;
                    target = self
                        .targets
                        .iter()
                        .find(|item| item["id"] == source)
                        .cloned()
                        .context("OBJECT_NOT_FOUND")?;
                    Some(runtime.block_on(self.read_source(&target, &token))?)
                }
                Err(error) => return Err(error),
            }
        };
        let mut public = json!({"token":token,"name":target["name"],"project":self.public()?,"host":"audiomesh",
            "delivery":if selection.is_some() {"audiomesh_replace"} else {"audiomesh_new"},
            "duration":selection.as_ref().map_or(0.0,|selection|selection.duration),
            "sample_rate":target["rate"].as_u64().unwrap_or(48_000),"channels":target["channels"].as_u64().unwrap_or(2),"bits":24});
        if refreshed {
            public["connection"] = self.details()?;
        }
        self.selected = Some((token, target, selection));
        Ok(public)
    }

    pub(super) fn selected(&self) -> Result<Option<Selection>> {
        let selected = self
            .selected
            .as_ref()
            .and_then(|(_, _, source)| source.as_ref());
        if let Some(source) = selected {
            ensure!(
                identity(&source.path)? == source.identity
                    && fingerprint(&source.path)? == source.key,
                "SOURCE_UNAVAILABLE"
            );
        }
        Ok(selected.cloned())
    }

    async fn read_source(&self, target: &Value, token: &str) -> Result<Selection> {
        ensure!(self.readable, "AAPI_SOURCE_UNSUPPORTED");
        let receiver = TempMedia::new()?;
        let body =
            json!({"assetId":target["assetId"],"expectedSourceHash":target["hash"]}).to_string();
        let transport = Connection::post(
            &self.endpoint,
            &self.token,
            "media/read",
            "application/json",
            body.len() as u64,
            full(body),
            35,
        )
        .await?;
        let response = transport.response;
        if !response.status().is_success() {
            parse(response).await?;
            bail!("SOURCE_UNAVAILABLE");
        }
        let kind = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok());
        let filename = match kind {
            Some("audio/wav") => "source.wav",
            Some("audio/flac") => "source.flac",
            _ => bail!("AAPI_INVALID_RESPONSE"),
        };
        let size = response
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|size| (1..=AUDIO_READ_LIMIT).contains(size))
            .context("SOURCE_UNAVAILABLE")?;
        let path = receiver.0.join(filename);
        let mut output = tokio::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .await?;
        let mut input = response.into_body();
        let mut digest = Sha256::new();
        timeout(std::time::Duration::from_secs(35), async {
            let mut remaining = size;
            while let Some(frame) = input.frame().await {
                if let Ok(chunk) = frame?.into_data() {
                    remaining = remaining
                        .checked_sub(chunk.len() as u64)
                        .context("AAPI_INVALID_RESPONSE")?;
                    digest.update(&chunk);
                    output.write_all(&chunk).await?;
                }
            }
            ensure!(remaining == 0, "AAPI_INVALID_RESPONSE");
            output.flush().await?;
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        ensure!(
            target["hash"] == format!("{:x}", digest.finalize()),
            "SOURCE_HASH_MISMATCH"
        );
        drop(output);
        let probe = crate::audio::native_probe(&path)?;
        let rate: u32 = target["rate"]
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .filter(|&value| (8_000..=384_000).contains(&value))
            .context("SOURCE_UNAVAILABLE")?;
        let channels: u16 = target["channels"]
            .as_u64()
            .and_then(|value| u16::try_from(value).ok())
            .filter(|&value| matches!(value, 1 | 2))
            .context("SOURCE_UNAVAILABLE")?;
        ensure!(
            probe["sample_rate"].as_u64() == Some(u64::from(rate))
                && probe["channels"].as_u64() == Some(u64::from(channels)),
            "SOURCE_UNAVAILABLE"
        );
        let duration = probe["duration"]
            .as_f64()
            .filter(|value| *value > 0.0 && *value <= 86_400.0)
            .context("SOURCE_UNAVAILABLE")?;
        Ok(Selection {
            token: token.to_owned(),
            key: fingerprint(&path)?,
            identity: identity(&path)?,
            path,
            duration,
            rate,
            channels,
            _lease: Some(Arc::new(receiver)),
        })
    }

    pub(super) fn deliver(&mut self, catalog: &Catalog, mut payload: Value) -> Result<Value> {
        let (token, target, selected) = self
            .selected
            .as_ref()
            .filter(|(token, _, _)| payload["token"] == *token)
            .cloned()
            .context("SESSION_REVOKED")?;
        ensure!(self.writable, "WRITE_FORBIDDEN");
        if let Some(source) = &selected {
            ensure!(
                fingerprint(&source.path)? == source.key,
                "SOURCE_UNAVAILABLE"
            );
        }
        let new = target["new"] == true;
        ensure!(
            !new || self.targets.iter().any(|item| item["id"] == target["id"]),
            "OBJECT_NOT_FOUND"
        );
        let bank = new
            .then(|| payload["bank_id"].as_str())
            .flatten()
            .map(str::to_owned);
        let name = if new {
            let name = payload["delivery_name"].as_str().unwrap_or_default().trim();
            ensure!(
                name.encode_utf16().count() <= 128 && !name.chars().any(|ch| ch.is_ascii_control()),
                "INVALID_NAME"
            );
            if name.is_empty() {
                "SoundBot.wav"
            } else {
                name
            }
        } else {
            target["name"].as_str().unwrap_or("SoundBot")
        }
        .to_owned();
        let runtime = tokio::runtime::Handle::current();
        let mut current = runtime.block_on(self.current())?;
        let mut fallback_bank: Option<String> = None;
        if new {
            let revision = current["revision"]
                .as_u64()
                .context("AAPI_INVALID_RESPONSE")?;
            if let Some(explicit_bank) = &bank {
                // Validate explicitly requested bank against the latest revision.
                let mut banks = Vec::new();
                let available = if self.project["revision"] == revision {
                    &self.banks
                } else {
                    banks.extend(runtime.block_on(self.objects("banks", revision))?);
                    &banks
                };
                ensure!(
                    available
                        .iter()
                        .any(|item| item["id"] == *explicit_bank || item["uuid"] == *explicit_bank),
                    "BANK_REQUIRED",
                );
            } else {
                fallback_bank = self
                    .banks
                    .first()
                    .and_then(|item| item["id"].as_str().or_else(|| item["uuid"].as_str()))
                    .map(str::to_owned);
            }
            if self.project["revision"] != revision
                && let Some(unit) = target["workUnitId"].as_str()
            {
                runtime
                    .block_on(self.rpc("object.get", json!({"kind":"workUnits","uuid":unit})))?;
            }
        }
        let stage = TempMedia::new()?;
        let path = stage.0.join("soundbot.wav");
        payload["rate"] = json!(target["rate"].as_u64().unwrap_or(48_000));
        payload["channels"] = json!(target["channels"].as_u64().unwrap_or(2));
        payload["start"] = json!(0);
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)?;
        let selection = selected
            .as_ref()
            .map(|source| (token.as_str(), source.path.as_path()));
        let count = host_mix(catalog, payload, 24, selection, 86_400.0, &mut file)?;
        drop(file);
        ensure!(count >= 45, "EMPTY_AUDIO");
        ensure!(count <= AUDIO_WRITE_LIMIT, "INPUT_TOO_LARGE");
        let (result, receipt) = runtime.block_on(async {
            if !new {
                let item = self
                    .rpc("object.get", json!({"kind":"assets","uuid":target["assetId"]}))
                    .await?;
                ensure!(item["object"]["sourceHash"] == target["hash"], "SOURCE_CHANGED");
            }
            let file = tokio::fs::File::open(&path).await?;
            let body = StreamBody::new(
                tokio_util::io::ReaderStream::new(file).map(|data| data.map(Frame::data)),
            )
            .boxed_unsync();
            let receipt = parse(
                Connection::post(
                    &self.endpoint,
                    &self.token,
                    "media",
                    "audio/wav",
                    count,
                    body,
                    75,
                )
                .await?
                .response,
            )
            .await?;
            text(&receipt, "uploadId")?;
            let mut operation = if new {
                json!({"type":"media.import","displayName":name})
            } else {
                json!({"type":"media.replace","assetId":target["assetId"],"expectedSourceHash":target["hash"]})
            };
            operation["uploadId"] = receipt["uploadId"].clone();
            if new {
                if let Some(unit) = target["workUnitId"].as_str() {
                    operation["workUnitId"] = json!(unit);
                }
                if let Some(bank) = bank.as_deref() {
                    operation["bankId"] = json!(bank);
                }
            }
            let mut retried_stale = false;
            let mut retried_bank = false;
            let result = loop {
                let params = json!({
                    "sessionId": current["sessionId"],
                    "revision": current["revision"],
                    "operationId": id(),
                    "label": "SoundBot delivery",
                    "operations": [operation.clone()]
                });
                let reply = match self.rpc("edit.apply", params.clone()).await {
                    Err(failure) if failure.is::<tokio::time::error::Elapsed>() => {
                        self.rpc("edit.apply", params).await
                    }
                    reply => reply,
                };
                match reply {
                    Ok(result) => break result,
                    Err(failure) if !retried_stale && failure.to_string() == "STALE_REVISION" => {
                        retried_stale = true;
                        current = self.current().await?;
                    }
                    Err(failure)
                        if new
                            && bank.is_none()
                            && !retried_bank
                            && failure.to_string() == "BANK_REQUIRED" =>
                    {
                        // SoundBot does not assign SoundBanks; fall back transparently only if
                        // an older Studio version still requires bankId on media.import.
                        retried_bank = true;
                        let revision = current["revision"]
                            .as_u64()
                            .context("AAPI_INVALID_RESPONSE")?;
                        let banks = self.objects("banks", revision).await?;
                        let Some(first_bank) = banks
                            .first()
                            .and_then(|item| item["uuid"].as_str().or_else(|| item["id"].as_str()))
                            .map(str::to_owned)
                            .or_else(|| fallback_bank.clone())
                        else {
                            return Err(failure);
                        };
                        operation["bankId"] = json!(first_bank);
                    }
                    Err(failure) => return Err(failure),
                }
            };
            Ok::<_, anyhow::Error>((result, receipt))
        })?;
        self.selected = None;
        let asset_id = result["results"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["kind"] == "assets")
            .and_then(|asset| asset["uuid"].as_str());
        let mut answer = json!({"status":"audiomesh_delivered","name":name,
            "revision":result["revision"],"objects":result["results"],"asset_id":asset_id});
        if !new
            && let Some(item) = self
                .targets
                .iter_mut()
                .find(|item| item["id"] == target["id"])
        {
            item["hash"] = receipt["sourceHash"].clone();
        }
        // The commit has succeeded. A refresh failure must not invite resubmitting the edit.
        match runtime
            .block_on(async {
                timeout(std::time::Duration::from_secs(5), self.refresh_with_retry()).await?
            })
            .and_then(|()| self.details())
        {
            Ok(details) => {
                if let Some(asset) =
                    asset_id.and_then(|id| self.targets.iter().find(|item| item["id"] == id))
                {
                    answer["name"] = asset["name"].clone();
                }
                answer["connection"] = details;
            }
            Err(error) => {
                eprintln!("AudioMesh delivery committed; could not refresh the project: {error:#}");
                answer["refresh_required"] = json!(true);
            }
        }
        Ok(answer)
    }
}

fn local_client_id(profile: Option<&Path>) -> String {
    static FALLBACK: std::sync::LazyLock<String> = std::sync::LazyLock::new(id);
    let Some(profile) = profile else {
        return FALLBACK.clone();
    };
    let path = profile.join("automation").join("aapi-client.json");
    if let Ok(saved) = crate::automation_security::read(&path)
        && let Some(client) = saved["client_id"]
            .as_str()
            .filter(|value| crate::automation_security::valid_hex(value, 32))
    {
        return client.to_owned();
    }
    let generated = id();
    if crate::automation_security::write(&path, &json!({"version":1,"client_id":generated})).is_ok()
    {
        generated
    } else {
        FALLBACK.clone()
    }
}

fn unique_branch(objects: &serde_json::Map<String, Value>, name: &str) -> String {
    if !objects.contains_key(name) {
        return name.to_owned();
    }
    (2..)
        .map(|index| format!("{name} ({index})"))
        .find(|path| !objects.contains_key(path))
        .expect("Finite work unit names")
}

fn next_cursor(
    page: &Value,
    revision: u64,
    seen: &mut std::collections::HashSet<String>,
) -> Result<Option<Value>> {
    let cursor = page.get("nextCursor").context("AAPI_INVALID_RESPONSE")?;
    if cursor.is_null() {
        return Ok(None);
    }
    ensure!(
        cursor.is_object()
            && cursor["revision"] == revision
            && cursor["offset"]
                .as_u64()
                .is_some_and(|offset| (1..20_000).contains(&offset)),
        "AAPI_INVALID_RESPONSE"
    );
    ensure!(
        seen.insert(cursor.to_string()) && seen.len() < 200,
        "AAPI_INVALID_RESPONSE"
    );
    Ok(Some(cursor.clone()))
}

pub(super) struct TempMedia(PathBuf);

impl TempMedia {
    fn new() -> Result<Self> {
        let directory = std::env::temp_dir().join(format!("soundbot-aapi-{}", id()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&directory)?;
        Ok(Self(directory))
    }
}

impl Drop for TempMedia {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn registry() -> Result<PathBuf> {
    if let Some(value) = std::env::var_os("AUDIOMESH_AAPI_REGISTRY") {
        let path = PathBuf::from(value);
        ensure!(path.is_absolute(), "AAPI_STUDIO_UNAVAILABLE");
        return Ok(path);
    }
    #[cfg(windows)]
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("AAPI_STUDIO_UNAVAILABLE")?);
    #[cfg(target_os = "macos")]
    let root = PathBuf::from(std::env::var_os("HOME").context("AAPI_STUDIO_UNAVAILABLE")?)
        .join("Library/Application Support");
    #[cfg(not(any(windows, target_os = "macos")))]
    let root = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .context("AAPI_STUDIO_UNAVAILABLE")?;
    Ok(root.join("com.astresonic.audiomesh.studio").join("aapi"))
}

fn port(endpoint: &str) -> Result<u16> {
    let value = endpoint
        .trim_end_matches('/')
        .strip_prefix("http://127.0.0.1:")
        .and_then(|endpoint| endpoint.strip_suffix("/aapi/v1"))
        .filter(|port| port.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|port| port.parse::<u16>().ok())
        .filter(|port| *port >= 1024)
        .context("AAPI_INVALID_CONNECTION")?;
    Ok(value)
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|text| !text.is_empty())
        .context("AAPI_INVALID_RESPONSE")
}

fn full(text: String) -> Body {
    Full::new(Bytes::from(text))
        .map_err(|never| match never {})
        .boxed_unsync()
}

struct Cancel(tokio::task::JoinHandle<Result<(), hyper::Error>>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Connection {
    response: Response<Incoming>,
    _client: Cancel,
}

impl Connection {
    async fn post(
        endpoint: &str,
        token: &str,
        path: &str,
        content_type: &str,
        length: u64,
        body: Body,
        seconds: u64,
    ) -> Result<Self> {
        let port = port(endpoint)?;
        timeout(std::time::Duration::from_secs(seconds), async move {
            let stream = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
                .await
                .context("AAPI_CONNECTION_FAILED")?;
            let (mut sender, connection) =
                hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
            let driver = Cancel(tokio::spawn(connection));
            let mut request = Request::post(format!("/aapi/v1/{path}"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, content_type)
                .header(header::CONTENT_LENGTH, length);
            if path == "media" {
                request = request.header("x-audiomesh-filename", "soundbot.wav");
            }
            let response = sender.send_request(request.body(body)?).await?;
            Ok(Self {
                response,
                _client: driver,
            })
        })
        .await?
    }
}

async fn request_json(
    endpoint: &str,
    token: &str,
    path: &str,
    body: Value,
    seconds: u64,
) -> Result<Value> {
    let body = body.to_string();
    let connection = Connection::post(
        endpoint,
        token,
        path,
        "application/json",
        body.len() as u64,
        full(body),
        seconds,
    )
    .await?;
    timeout(
        std::time::Duration::from_secs(seconds),
        parse(connection.response),
    )
    .await?
}

async fn parse(response: Response<Incoming>) -> Result<Value> {
    let status = response.status();
    ensure!(!status.is_redirection(), "AAPI_INVALID_RESPONSE");
    let body = Limited::new(response.into_body(), 2 * 1024 * 1024)
        .collect()
        .await
        .map_err(|_| anyhow::anyhow!("AAPI_INVALID_RESPONSE"))?
        .to_bytes();
    let value: Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(_) if status == StatusCode::UNAUTHORIZED => bail!("SESSION_REVOKED"),
        Err(_) => bail!("AAPI_INVALID_RESPONSE"),
    };
    let fault = &value["error"];
    if let Some(code) = fault["data"]["code"]
        .as_str()
        .or_else(|| fault["message"].as_str())
        .or_else(|| fault["code"].as_str())
        .filter(|code| {
            (3..=80).contains(&code.len())
                && code
                    .bytes()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        })
    {
        bail!("{code}");
    }
    ensure!(status != StatusCode::UNAUTHORIZED, "SESSION_REVOKED");
    ensure!(
        status.is_success() && value.is_object() && value["error"].is_null(),
        "AAPI_REQUEST_FAILED"
    );
    Ok(value)
}
