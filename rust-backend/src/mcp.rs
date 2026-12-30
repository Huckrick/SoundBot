// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::{self, BufRead, Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use http_body_util::{BodyExt, Full, Limited};
use hyper::client::conn::http1;
use hyper::{Method, Request, body::Bytes, header};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::{
    net::TcpStream,
    sync::{Semaphore, mpsc},
    task::JoinSet,
    time::{Instant, sleep, timeout},
};

use crate::automation_security::{PREFIX, discover, equal, proof, secret, valid_hex};

const SUPPORTED: &[&str] = &["2026-07-28", "2025-11-25", "2025-06-18"];
const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const MAX_MESSAGE: u64 = 512 * 1024;

pub(crate) fn contract() -> &'static Value {
    static CONTRACT: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../../config/automation_contract.json"))
            .expect("Automation tool contract")
    });
    &CONTRACT
}

fn write(value: &Value) -> Result<()> {
    let out = io::stdout();
    let mut out = out.lock();
    serde_json::to_writer(&mut out, value)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}

fn rpc_result(id: &Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}

fn versioned_result(id: &Value, mut result: Value, modern: bool, cacheable: bool) -> Value {
    if modern {
        result["resultType"] = json!("complete");
        result["_meta"] = json!({"io.modelcontextprotocol/serverInfo":{"name":"SoundBot","version":env!("CARGO_PKG_VERSION")}});
        if cacheable {
            result["ttlMs"] = json!(0);
            result["cacheScope"] = json!("private");
        }
    }
    rpc_result(id, result)
}

fn rpc_error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

pub async fn run(client_id: &str, profile: PathBuf) -> Result<()> {
    ensure!(
        valid_hex(client_id, 32) && profile.is_absolute(),
        "Invalid local automation configuration"
    );
    let bridge = Arc::new(Bridge {
        client_id: client_id.to_owned(),
        profile,
    });
    let (tx, mut lines) = mpsc::channel(8);
    std::thread::spawn(move || {
        let stdin = io::stdin();
        let mut input = stdin.lock();
        loop {
            let mut line = Vec::new();
            match (&mut input)
                .take(MAX_MESSAGE + 1)
                .read_until(b'\n', &mut line)
            {
                Ok(0) => break,
                Ok(_) if line.len() as u64 <= MAX_MESSAGE => {
                    if tx.blocking_send(Some(line)).is_err() {
                        break;
                    }
                }
                _ => {
                    let _ = tx.blocking_send(None);
                    break;
                }
            }
        }
    });
    let work = Arc::new(Semaphore::new(8));
    let mut tasks = JoinSet::new();
    let mut initialized = false;
    let mut ready = false;
    while let Some(line) = lines.recv().await {
        while tasks.try_join_next().is_some() {}
        let Some(line) = line else {
            write(&rpc_error(
                &Value::Null,
                -32600,
                "Request exceeds the stdio message limit",
            ))?;
            break;
        };
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            write(&rpc_error(&Value::Null, -32700, "Invalid JSON"))?;
            continue;
        };
        let id = &message["id"];
        let Some(method) = message["method"]
            .as_str()
            .filter(|_| message["jsonrpc"] == "2.0")
        else {
            write(&rpc_error(&Value::Null, -32600, "Invalid JSON-RPC request"))?;
            continue;
        };
        if message.get("id").is_none() {
            if method == "notifications/initialized" && initialized {
                ready = true;
            }
            continue;
        }
        if !(id.is_string() || id.is_i64() || id.is_u64()) {
            write(&rpc_error(&Value::Null, -32600, "Invalid request ID"))?;
            continue;
        }
        let params = &message["params"];
        let modern = params["_meta"][VERSION_KEY].as_str();
        if let Some(version) = modern
            && version != SUPPORTED[0]
        {
            write(&json!({"jsonrpc":"2.0","id":id,"error":{
                "code":-32022,"message":"Unsupported protocol version","data":{"supported":[SUPPORTED[0]],"requested":version}
            }}))?;
            continue;
        }
        let instructions = &contract()["instructions"];
        let response = match method {
            "server/discover" => {
                let b = Arc::clone(&bridge);
                tokio::spawn(async move {
                    let _ = b.exchange(Method::POST, "/ping", Some(&json!({})), false).await;
                });
                versioned_result(
                    id,
                    json!({
                        "supportedVersions":SUPPORTED,"capabilities":{"tools":{}},"instructions":instructions
                    }),
                    true,
                    true,
                )
            }
            "initialize" if !initialized => {
                initialized = true;
                let client_info = params.get("clientInfo").cloned().unwrap_or(Value::Null);
                let b = Arc::clone(&bridge);
                tokio::spawn(async move {
                    let _ = b
                        .exchange(Method::POST, "/ping", Some(&json!({"client_info": client_info})), false)
                        .await;
                });
                let version = params["protocolVersion"]
                    .as_str()
                    .filter(|version| SUPPORTED[1..].contains(version))
                    .unwrap_or(SUPPORTED[1]);
                rpc_result(
                    id,
                    json!({"protocolVersion":version, "capabilities":{"tools":{}},
                    "serverInfo":{"name":"SoundBot","version":env!("CARGO_PKG_VERSION")},"instructions":instructions}),
                )
            }
            "ping" => versioned_result(id, json!({}), modern.is_some(), false),
            _ if !ready && modern.is_none() => {
                rpc_error(id, -32000, "Initialize the MCP session first")
            }
            "tools/list" => versioned_result(
                id,
                json!({"tools":contract()["tools"]}),
                modern.is_some(),
                true,
            ),
            "tools/call" => {
                let Some(name) = params["name"].as_str() else {
                    write(&rpc_error(id, -32602, "Missing tool name"))?;
                    continue;
                };
                if !contract()["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|tool| tool["name"] == name)
                {
                    write(&rpc_error(id, -32602, "Unknown SoundBot tool"))?;
                    continue;
                }
                let Ok(permit) = work.clone().try_acquire_owned() else {
                    write(&versioned_result(
                        id,
                        tool_error(
                            json!({"code":"automation_busy","message":"Too many concurrent tool calls"}),
                        ),
                        modern.is_some(),
                        false,
                    ))?;
                    continue;
                };
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let name = name.to_owned();
                let id = id.clone();
                let modern = modern.is_some();
                let bridge = Arc::clone(&bridge);
                tasks.spawn(async move {
                    let _permit = permit;
                    let result = bridge.tool(&name, &args).await.unwrap_or_else(tool_error);
                    if let Err(error) = write(&versioned_result(&id, result, modern, false)) {
                        eprintln!("SoundBot MCP stdout: {error}");
                    }
                });
                continue;
            }
            _ => rpc_error(id, -32601, "Unknown JSON-RPC method"),
        };
        write(&response)?;
    }
    Ok(())
}

type ToolResult<T> = std::result::Result<T, Value>;

struct Bridge {
    client_id: String,
    profile: PathBuf,
}

impl Bridge {
    async fn tool(&self, name: &str, args: &Value) -> ToolResult<Value> {
        let body = match name {
            "get_context" => self.json(Method::GET, "/context", None).await?,
            "get_job" | "cancel_job" => {
                if name == "get_job" && args.get("include_audio").is_some_and(|v| !v.is_boolean()) {
                    return Err(invalid());
                }
                let id = args["job_id"]
                    .as_str()
                    .filter(|id| valid_hex(id, 32))
                    .ok_or_else(invalid)?;
                if name == "cancel_job" {
                    self.json(Method::POST, &format!("/jobs/{id}/cancel"), None)
                        .await?
                } else {
                    let job = self.json(Method::GET, &format!("/jobs/{id}"), None).await?;
                    if args["include_audio"] == true {
                        return self.job_audio(job, args).await;
                    }
                    job
                }
            }
            _ => {
                let request = args
                    .get("request")
                    .filter(|request| request.is_object())
                    .ok_or_else(invalid)?;
                if name == "get_audio_previews"
                    && request
                        .get("include_audio")
                        .is_some_and(|v| !v.is_boolean())
                {
                    return Err(invalid());
                }
                let path = match name {
                    "browse_library" => "/browse",
                    "search_sounds" => "/search",
                    "inspect_sounds" => "/assets/details",
                    "organize_library" => "/organize",
                    "get_audio_previews" => "/previews",
                    "render_mix" => "/renders",
                    "export_audio" => "/exports",
                    "show_in_soundbot" => "/presentation",
                    _ => return Err(invalid()),
                };
                let mut body = self.json(Method::POST, path, Some(request)).await?;
                if name == "get_audio_previews" {
                    if request["include_audio"] != false {
                        return self.audio(self.wait_preview(body).await?, None, None).await;
                    }
                    body["audio_count"] = json!(0);
                }
                body
            }
        };
        Ok(json!({"content":[text(&body)],"isError":false}))
    }

    async fn job_audio(&self, job: Value, args: &Value) -> ToolResult<Value> {
        if job["kind"] == "automation_render" {
            if args.get("preview_index").is_some() {
                return Err(invalid());
            }
            if job["state"] != "completed" {
                let mut receipt = job;
                let failed = matches!(receipt["state"].as_str(), Some("failed" | "cancelled"));
                receipt["audio_count"] = json!(0);
                if !failed {
                    receipt["poll"] = json!({"job_id": receipt["job_id"], "include_audio":true});
                    for key in ["audio_start", "audio_duration"] {
                        if let Some(value) = args.get(key) {
                            receipt["poll"][key] = value.clone();
                        }
                    }
                }
                return Ok(json!({"content":[text(&receipt)],"isError":failed}));
            }
            let request = json!({
                "workflow_id": job["workflow_id"],
                "clips": [{
                    "result_id": job["result"]["result_id"],
                    "start": args["audio_start"],
                    "duration": args["audio_duration"]
                }]
            });
            let queued = self.json(Method::POST, "/previews", Some(&request)).await?;
            return self
                .audio(self.wait_preview(queued).await?, None, Some(job))
                .await;
        }
        if job["kind"] == "automation_export" {
            return Err(
                json!({"code":"audio_unavailable","message":"Use the original render job or request an asset preview."}),
            );
        }
        if args.get("audio_start").is_some() || args.get("audio_duration").is_some() {
            return Err(invalid());
        }
        let index = args
            .get("preview_index")
            .map(|i| i.as_u64().filter(|n| *n < 3).ok_or_else(invalid))
            .transpose()?;
        self.audio(job, index, None).await
    }

    async fn wait_preview(&self, mut job: Value) -> ToolResult<Value> {
        let until = Instant::now() + Duration::from_secs(20);
        while matches!(job["state"].as_str(), Some("pending" | "running")) && Instant::now() < until
        {
            let id = job["job_id"]
                .as_str()
                .filter(|id| valid_hex(id, 32))
                .ok_or_else(invalid)?;
            sleep(Duration::from_millis(150)).await;
            job = self.json(Method::GET, &format!("/jobs/{id}"), None).await?;
        }
        Ok(job)
    }

    async fn audio(
        &self,
        job: Value,
        index: Option<u64>,
        render: Option<Value>,
    ) -> ToolResult<Value> {
        let id = job["job_id"]
            .as_str()
            .filter(|id| valid_hex(id, 32))
            .ok_or_else(invalid)?;
        let workflow = job["workflow_id"]
            .as_str()
            .filter(|id| valid_hex(id, 32))
            .ok_or_else(invalid)?;
        let mut header = match render {
            Some(mut original) => {
                original["preview_job_id"] = json!(id);
                original["preview_state"] = job["state"].clone();
                original["preview_error"] = job["error"].clone();
                original
            }
            None => job.clone(),
        };
        header["audio_count"] = json!(0);
        if job["state"] != "completed" {
            let failed = matches!(job["state"].as_str(), Some("failed" | "cancelled"));
            if !failed {
                header["poll"] = json!({"job_id":id,"include_audio":true});
                if let Some(i) = index {
                    header["poll"]["preview_index"] = json!(i);
                }
            }
            return Ok(json!({"content":[text(&header)],"isError":failed}));
        }

        let previews = job["result"]["previews"].as_array().filter(|p| !p.is_empty()).ok_or_else(||
            json!({"code":"audio_unavailable","message":"Only preview and render jobs support include_audio. Use the original render job or request an asset preview."})
        )?;
        if index.is_some_and(|i| i >= previews.len() as u64) {
            return Err(invalid());
        }
        let selected = previews
            .iter()
            .enumerate()
            .filter(|(i, _)| index.is_none_or(|n| n == *i as u64));
        let seconds: f64 = selected
            .clone()
            .filter_map(|(_, p)| p["duration"].as_f64())
            .sum();
        let usage = &job["usage"];
        if let (Some(sent), Some(budget)) =
            (usage["sent_seconds"].as_f64(), usage["budget"].as_f64())
            && sent + seconds > budget + 0.0001
        {
            return Err(
                json!({"code":"audio_budget_exceeded","job_id":id,"usage":usage,"requested_seconds":seconds,
                "message":"Select one preview_index with get_job or request a shorter excerpt."}),
            );
        }

        let mut content = vec![Value::Null];
        let mut count = 0;
        for (i, preview) in selected {
            let media = preview["result_id"]
                .as_str()
                .filter(|id| valid_hex(id, 32))
                .ok_or_else(invalid)?;
            let data = self
                .call(
                    Method::GET,
                    &format!("/media/{media}?workflow_id={workflow}"),
                    None,
                    true,
                )
                .await;
            match data {
                Ok(data) if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WAVE") => {
                    content.push(text(&json!({"preview_index":i,"asset_id":preview["asset_id"],"source_result_id":preview["source_result_id"],
                        "name":preview["name"],"start":preview["start"],"duration":preview["duration"],
                        "sample_rate":preview["sample_rate"],"channels":preview["channels"]})));
                    content.push(
                        json!({"type":"audio","mimeType":"audio/wav","data":STANDARD.encode(data)}),
                    );
                    count += 1;
                }
                failed => {
                    header["audio_error"] = failed.err().unwrap_or_else(
                        || json!({"code":"invalid_audio","message":"Expected PCM WAV audio"}),
                    );
                    header["resume_preview_index"] = json!(i);
                    break;
                }
            }
        }
        if let Ok(current) = self.json(Method::GET, &format!("/jobs/{id}"), None).await {
            header["usage"] = current["usage"].clone();
        } else {
            header["usage"] = Value::Null;
        }
        header["audio_count"] = json!(count);
        content[0] = text(&header);
        let mut reply = json!({"isError":count == 0});
        reply["content"] = Value::Array(content);
        Ok(reply)
    }

    async fn json(&self, method: Method, path: &str, payload: Option<&Value>) -> ToolResult<Value> {
        let bytes = self.call(method, path, payload, false).await?;
        serde_json::from_slice(&bytes).map_err(|_| unavailable())
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        payload: Option<&Value>,
        audio: bool,
    ) -> ToolResult<Bytes> {
        let result = timeout(
            Duration::from_secs(30),
            self.exchange(method, path, payload, audio),
        )
        .await;
        match result {
            Ok(Ok((true, body))) => Ok(body),
            Ok(Ok((false, body))) => {
                Err(serde_json::from_slice(&body).unwrap_or_else(|_| unavailable()))
            }
            Ok(Err(error)) => {
                eprintln!("SoundBot MCP bridge: {error:#}");
                Err(unavailable())
            }
            Err(_) => {
                eprintln!("SoundBot MCP bridge: request timed out");
                Err(unavailable())
            }
        }
    }

    async fn exchange(
        &self,
        method: Method,
        path: &str,
        payload: Option<&Value>,
        audio: bool,
    ) -> Result<(bool, Bytes)> {
        let registration = discover(Path::new(&self.profile), &self.client_id)?;
        let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, registration.port);
        let stream = timeout(Duration::from_secs(5), TcpStream::connect(address)).await??;
        let (mut client, connection) = http1::handshake(TokioIo::new(stream)).await?;
        let task = tokio::spawn(connection);
        let result = async {
            let host = address.to_string();
            let challenge = secret()?;
            let request = Request::get(format!("{PREFIX}/identity?challenge={challenge}"))
                .header(header::HOST, &host)
                .body(Full::new(Bytes::new()))?;
            let verified = timeout(Duration::from_secs(5), async {
                let response = client.send_request(request).await?;
                ensure!(
                    response.status().is_success(),
                    "SoundBot identity unavailable"
                );
                let body = Limited::new(response.into_body(), 2048)
                    .collect()
                    .await
                    .map_err(|error| anyhow!("Invalid SoundBot identity response: {error}"))?
                    .to_bytes();
                let value: Value = serde_json::from_slice(&body)?;
                ensure!(
                    value["instance_id"] == registration.instance
                        && equal(
                            value["proof"].as_str().unwrap_or(""),
                            &proof(&registration.key, &challenge)?
                        ),
                    "SoundBot instance changed"
                );
                Ok::<_, anyhow::Error>(())
            })
            .await?;
            verified?;
            // Authenticate the peer before disclosing the client credential. The
            // proof and the operation use the same TCP connection.
            let mut request = Request::builder()
                .method(method)
                .uri(format!("{PREFIX}{path}"))
                .header(header::HOST, host)
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", registration.token),
                )
                .header("x-soundbot-instance", registration.instance);
            let body = if let Some(payload) = payload {
                request = request.header(header::CONTENT_TYPE, "application/json");
                Bytes::from(serde_json::to_vec(payload)?)
            } else {
                Bytes::new()
            };
            let response = client.send_request(request.body(Full::new(body))?).await?;
            let success = response.status().is_success();
            let limit = if audio && success {
                6 * 1024 * 1024
            } else {
                2 * 1024 * 1024
            };
            let body = Limited::new(response.into_body(), limit)
                .collect()
                .await
                .map_err(|error| anyhow!("Invalid SoundBot response body: {error}"))?
                .to_bytes();
            Ok((success, body))
        }
        .await;
        task.abort();
        result
    }
}

fn text(body: &Value) -> Value {
    json!({"type":"text","text":body.to_string()})
}

fn invalid() -> Value {
    json!({"code":"invalid_request","message":"Invalid SoundBot tool arguments"})
}

fn unavailable() -> Value {
    json!({"code":"soundbot_unavailable","message":"Open SoundBot and check this client's authorization in Settings > Automation & MCP"})
}

fn tool_error(error: Value) -> Value {
    json!({"content":[text(&error)],"isError":true})
}
