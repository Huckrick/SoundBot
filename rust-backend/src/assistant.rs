// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use futures_util::{
    StreamExt,
    future::{Either, select},
    stream::poll_fn,
};
use http_body_util::{BodyExt, StreamBody};
use hyper::{
    Method, Response, StatusCode,
    body::{Bytes, Frame},
};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use url::Url;

use crate::catalog::{Catalog, Search};
use crate::provider_http;
use crate::server::{Reply, error, invalid_request, missing_project, reply_json};

const PROVIDERS: &[&str] = &[
    "lm_studio",
    "ollama",
    "openai",
    "kimi",
    "deepseek",
    "siliconflow",
    "custom",
];
const EMBEDDINGS: &[&str] = &["default", "local", "external"];
const INTENT: &str = r#"You are SoundBot's sound effects assistant. Classify the last message as a conversational request or a search of the sound library. Output only JSON: {"type":"search","keywords":["english sound effect keyword"]} or {"type":"chat"}. Use specific sound sources, materials and actions."#;

#[derive(Clone)]
pub struct Assistant {
    path: PathBuf,
    config: Arc<Mutex<Value>>,
}

impl Assistant {
    pub fn open(path: PathBuf) -> Result<Self> {
        let mut config: Value = serde_json::from_str(include_str!("../../config/ai_config.json"))?;
        config["llm"]["provider"] = json!("lm_studio");
        if let Ok(data) = fs::read(&path) {
            match serde_json::from_slice::<Value>(&data) {
                Ok(saved) if saved.is_object() => merge(&mut config, &redacted(&saved, false)),
                _ => eprintln!("Unable to load stored assistant settings"),
            }
        }
        // Unsupported providers in historical settings were disabled in the
        // previous release. Preserve their metadata for a later explicit edit.
        if !config["llm"]["provider"]
            .as_str()
            .is_some_and(|value| PROVIDERS.contains(&value))
        {
            config["llm"]["provider"] = json!("lm_studio");
        }
        if !config["embedding"]["provider"]
            .as_str()
            .is_some_and(|value| EMBEDDINGS.contains(&value))
        {
            config["embedding"]["provider"] = json!("default");
        }
        Ok(Self {
            path,
            config: Arc::new(Mutex::new(config)),
        })
    }

    pub fn route(&self, catalog: &Catalog, method: &Method, action: &str, payload: Value) -> Reply {
        if method == Method::POST && action == "chat" {
            return self.chat(catalog, payload);
        }
        let result = match (method, action) {
            (&Method::GET,"config") => self.config().map(|config| {
                let public = redacted(&config, false);
                json!({"success":true,"llm":{"provider":public["llm"]["provider"],
                    "config":providers(&public,"llm",PROVIDERS),"available_services":self.services(&config)},
                    "embedding":{"provider":public["embedding"]["provider"],"config":providers(&public,"embedding",EMBEDDINGS)}})
            }),
            (&Method::POST,"config") => self.save(&payload),
            (&Method::POST,"config/test") => self.check(&payload),
            (&Method::GET,"status") => self.config().map(|config| {
                let provider = config["llm"]["provider"].as_str().unwrap_or("lm_studio");
                let available = self.services(&config);
                json!({"success":true,"llm":{"provider":provider,
                    "available": if matches!(provider,"lm_studio" | "ollama") { available[provider] == true }
                    else { endpoint(&config["llm"][provider],provider,"models").is_ok() }},
                    "embedding":{"available":false,"provider":config["embedding"]["provider"]}})
            }),
            _ => return error(StatusCode::NOT_FOUND,"not_found","Unknown assistant endpoint"),
        };
        match result {
            Ok(payload) => reply_json(StatusCode::OK, payload),
            Err(_) => error(StatusCode::BAD_REQUEST, "invalid_ai_config", "助手配置无效"),
        }
    }

    fn config(&self) -> Result<Value> {
        self.config
            .lock()
            .map(|value| value.clone())
            .map_err(|_| anyhow::anyhow!("Assistant configuration unavailable"))
    }

    fn save(&self, payload: &Value) -> Result<Value> {
        let provider = provider_field(payload, "llm_provider", PROVIDERS)?;
        let embedding = provider_field(payload, "embedding_provider", EMBEDDINGS)?;
        let mut config = self
            .config
            .lock()
            .map_err(|_| anyhow::anyhow!("Assistant configuration unavailable"))?;
        let mut candidate = config.clone();
        merge_provider(&mut candidate["llm"][provider], payload.get("llm_config"))?;
        merge_provider(
            &mut candidate["embedding"][embedding],
            payload.get("embedding_config"),
        )?;
        endpoint(&candidate["llm"][provider], provider, "models")?;
        candidate["llm"]["provider"] = json!(provider);
        candidate["embedding"]["provider"] = json!(embedding);
        let public = redacted(&candidate, false);
        let staging = self
            .path
            .with_extension(format!("{}.tmp", crate::automation_security::id()));
        let result = (|| {
            use std::io::Write;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&staging)?;
            serde_json::to_writer_pretty(&mut file, &public)?;
            file.flush()?;
            file.sync_all()?;
            drop(file);
            fs::rename(&staging, &self.path)?;
            Ok::<_, anyhow::Error>(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(staging);
        }
        result?;
        *config = candidate;
        Ok(json!({"success":true,"message":"配置已保存","text_index_stale":[]}))
    }

    fn check(&self, payload: &Value) -> Result<Value> {
        let config = self.config()?;
        let provider = provider_field(payload, "llm_provider", PROVIDERS)?;
        let mut current = config["llm"][provider].clone();
        merge_provider(&mut current, payload.get("llm_config"))?;
        let outcome = tokio::runtime::Handle::current().block_on(models(provider, &current));
        let mut result = outcome.unwrap_or_else(|_| {
            json!({"success":false,"code":"connection_failed",
            "message":"无法连接到 LLM 服务","models":[],"retryable":true})
        });
        result["llm"] = result.clone();
        Ok(result)
    }

    fn services(&self, config: &Value) -> Value {
        json!({"lm_studio":local_listener(&config["llm"]["lm_studio"]),
            "ollama":local_listener(&config["llm"]["ollama"])})
    }

    fn chat(&self, catalog: &Catalog, payload: Value) -> Reply {
        let Some(message) = payload["message"]
            .as_str()
            .map(str::trim)
            .filter(|message| !message.is_empty() && message.chars().count() <= 16_384)
        else {
            return invalid_request();
        };
        let project = payload["project_id"].as_str().unwrap_or("default");
        if !catalog.project_exists(project).unwrap_or(false) {
            return missing_project();
        }
        let Ok(config) = self.config() else {
            return error(
                StatusCode::SERVICE_UNAVAILABLE,
                "assistant_unavailable",
                "助手配置暂不可用",
            );
        };
        let message = message.to_owned();
        let project = project.to_owned();
        let catalog = catalog.clone();
        let (sender, mut receiver) = mpsc::channel(3);
        tokio::spawn(async move {
            if send(&sender, json!({"type":"thinking","content":"..."}))
                .await
                .is_err()
            {
                return;
            }
            let Either::Left((answer, _)) = select(
                Box::pin(intent(&config, &payload, &message)),
                Box::pin(sender.closed()),
            )
            .await
            else {
                return;
            };
            let provider = config["llm"]["provider"].as_str().unwrap_or("lm_studio");
            if answer["type"] == "chat" {
                let language = match payload["locale"].as_str() {
                    Some("zh-CN") => "Simplified Chinese",
                    Some("zh-TW") => "Traditional Chinese",
                    Some("ja") => "Japanese",
                    Some("pt-BR") => "Brazilian Portuguese",
                    Some("es") => "Spanish",
                    Some("en") => "English",
                    _ => "the user's language",
                };
                let prompt = format!(
                    "You are the SoundBot assistant. Answer briefly and directly in {language}."
                );
                let Either::Left((reply, _)) = select(
                    Box::pin(completion(
                        provider,
                        &config["llm"][provider],
                        &payload,
                        &message,
                        &prompt,
                        512,
                    )),
                    Box::pin(sender.closed()),
                )
                .await
                else {
                    return;
                };
                let event = match reply {
                    Ok(text) => json!({"type":"chat","content":text}),
                    Err(_) => {
                        json!({"type":"error","code":"assistant_unavailable","retryable":true})
                    }
                };
                let _ = send(&sender, event).await;
            } else {
                let keywords: Vec<_> = match &answer["keywords"] {
                    Value::Array(words) => {
                        words.iter().filter_map(Value::as_str).take(12).collect()
                    }
                    Value::String(word) => vec![word],
                    _ => Vec::new(),
                };
                let query = keywords.join(" ");
                let effective: String = if query.trim().is_empty() {
                    &message
                } else {
                    query.trim()
                }
                .chars()
                .take(300)
                .collect();
                let folder = payload["folder"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                if payload["catalog_view"] == true {
                    let _ = send(
                        &sender,
                        json!({"type":"catalog_query","query":effective,"project_id":project,"folder":folder}),
                    )
                    .await;
                } else {
                    let _ = send(
                        &sender,
                        json!({"type":"searching","query":effective,"content":answer["response"]}),
                    )
                    .await;
                    let limit = payload["top_k"].as_i64().unwrap_or(20).clamp(1, 100);
                    let work = tokio::task::spawn_blocking(move || {
                        let page = catalog.find(&project, &Search{q:effective,folder,limit:Some(limit),include_total:Some(false),..Search::default()})?;
                        let results: Vec<_> = page["files"].as_array().into_iter().flatten().cloned().map(|mut item| {
                            item["file_path"] = item["path"].clone();
                            item["file_id"] = item["id"].clone();
                            item["similarity"] = json!(item["rank"].as_f64().unwrap_or(0.0).abs().min(1.0));
                            item["metadata"] = json!({"file_id":item["id"],"sample_rate":item["sample_rate"],
                                "channels":item["channels"],"tags":item["tags"]});
                            item
                        }).collect();
                        Ok::<_,anyhow::Error>(json!({"type":"results","results":results,"count":results.len(),
                            "summary":format!("找到 {} 条相关音效",results.len()),"project_id":project}))
                    }).await;
                    let event = work.ok().and_then(Result::ok).unwrap_or_else(
                        || json!({"type":"error","code":"ai_chat_failed","retryable":false}),
                    );
                    let _ = send(&sender, event).await;
                }
            }
            let _ = sender.send(Bytes::from_static(b"data: [DONE]\n\n")).await;
        });
        let stream = poll_fn(move |context| receiver.poll_recv(context))
            .map(|bytes| Ok::<_, std::io::Error>(Frame::data(bytes)));
        Response::builder()
            .header("content-type", "text/event-stream")
            .header("cache-control", "no-cache")
            .header("x-accel-buffering", "no")
            .body(StreamBody::new(stream).boxed_unsync())
            .expect("Static SSE headers")
    }
}

async fn send(sender: &mpsc::Sender<Bytes>, value: Value) -> Result<()> {
    sender
        .send(Bytes::from(format!("data: {value}\n\n")))
        .await?;
    Ok(())
}

fn provider_field<'a>(payload: &'a Value, name: &str, allowed: &[&str]) -> Result<&'a str> {
    payload[name]
        .as_str()
        .filter(|value| allowed.contains(value))
        .context("Unsupported assistant provider")
}

fn providers(config: &Value, section: &str, allowed: &[&str]) -> Value {
    json!(
        allowed
            .iter()
            .filter_map(|key| config[section].get(*key).map(|value| (*key, value)))
            .collect::<std::collections::BTreeMap<_, _>>()
    )
}

fn merge(root: &mut Value, update: &Value) {
    if let (Some(target), Some(source)) = (root.as_object_mut(), update.as_object()) {
        for (key, value) in source {
            merge(target.entry(key).or_insert(Value::Null), value);
        }
    } else {
        *root = update.clone();
    }
}

fn merge_provider(root: &mut Value, update: Option<&Value>) -> Result<()> {
    if let Some(update) = update {
        ensure!(
            update.is_object(),
            "Expected a provider configuration object"
        );
        for key in [
            "base_url",
            "model",
            "type",
            "api_key",
            "dimension",
            "headers",
        ] {
            if let Some(value) = update.get(key) {
                root[key] = value.clone();
            }
        }
    }
    Ok(())
}

fn redacted(value: &Value, in_headers: bool) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter_map(|(key, value)| {
                    let lower = key.to_ascii_lowercase();
                    let sensitive = [
                        "authorization",
                        "token",
                        "api-key",
                        "api_key",
                        "cookie",
                        "secret",
                        "password",
                        "signature",
                    ]
                    .iter()
                    .any(|part| lower.contains(part));
                    (lower != "api_key" && (!in_headers || !sensitive))
                        .then(|| (key.clone(), redacted(value, lower == "headers")))
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| redacted(item, in_headers))
                .collect(),
        ),
        _ => value.clone(),
    }
}

fn local_listener(config: &Value) -> bool {
    let Ok(url) = endpoint(config, "custom", "models") else {
        return false;
    };
    let port = url.port_or_known_default().unwrap_or(0);
    let address = match url.host_str() {
        Some("localhost" | "127.0.0.1") => std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Some("[::1]") => std::net::SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port)),
        _ => return false,
    };
    std::net::TcpStream::connect_timeout(&address, Duration::from_millis(60)).is_ok()
}

fn endpoint(config: &Value, provider: &str, suffix: &str) -> Result<Url> {
    let base = config["base_url"]
        .as_str()
        .context("Missing provider endpoint")?
        .trim_end_matches('/');
    let url = Url::parse(&format!("{base}/{suffix}"))?;
    ensure!(
        url.host_str().is_some()
            && url.fragment().is_none()
            && url.query().is_none()
            && url.username().is_empty()
            && url.password().is_none(),
        "Invalid provider endpoint"
    );
    ensure!(
        url.scheme() == "https"
            || (url.scheme() == "http" && matches!(provider, "lm_studio" | "ollama" | "custom")),
        "Provider requires HTTPS"
    );
    Ok(url)
}

fn headers(config: &Value) -> Result<Vec<(String, String)>> {
    let mut current = std::collections::BTreeMap::from([
        ("accept".to_owned(), "application/json".to_owned()),
        ("content-type".to_owned(), "application/json".to_owned()),
    ]);
    if let Some(secret) = config["api_key"]
        .as_str()
        .filter(|secret| !secret.is_empty())
    {
        current.insert("authorization".to_owned(), format!("Bearer {secret}"));
    }
    if let Some(headers) = config["headers"].as_object() {
        ensure!(headers.len() <= 32, "Too many provider headers");
        for (name, value) in headers {
            let value = value
                .as_str()
                .filter(|value| value.len() <= 8192)
                .context("Invalid header value")?;
            current.insert(name.to_ascii_lowercase(), value.to_owned());
        }
    }
    Ok(current.into_iter().collect())
}

async fn models(provider: &str, config: &Value) -> Result<Value> {
    let response = provider_http::request(
        &endpoint(config, provider, "models")?,
        &headers(config)?,
        None,
        Duration::from_secs(10),
    )
    .await?;
    if response.status != 200 {
        return Ok(
            json!({"success":false,"code":"provider_rejected","retryable":response.status==429 || response.status>=500,
            "models":[],"message":format!("连接失败: HTTP {}",response.status)}),
        );
    }
    let data: Value = serde_json::from_slice(&response.data)?;
    let models: Vec<_> = data
        .as_array()
        .or_else(|| data["data"].as_array())
        .or_else(|| data["models"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|item| {
            item.as_str()
                .or_else(|| item["id"].as_str())
                .or_else(|| item["name"].as_str())
        })
        .take(1000)
        .map(str::to_owned)
        .collect();
    Ok(
        json!({"success":true,"message":format!("连接成功，找到 {} 个模型",models.len()),"models":models}),
    )
}

async fn intent(config: &Value, payload: &Value, message: &str) -> Value {
    let provider = config["llm"]["provider"].as_str().unwrap_or("lm_studio");
    let result = completion(
        provider,
        &config["llm"][provider],
        payload,
        message,
        INTENT,
        256,
    )
    .await;
    if let Ok(text) = result {
        for (offset, _) in text.match_indices('{') {
            let mut parser =
                serde_json::Deserializer::from_str(&text[offset..]).into_iter::<Value>();
            if let Some(Ok(value)) = parser.next()
                && matches!(value["type"].as_str(), Some("chat" | "search"))
            {
                return value;
            }
        }
    }
    json!({"type":"search","keywords":[message]})
}

async fn completion(
    provider: &str,
    config: &Value,
    payload: &Value,
    message: &str,
    prompt: &str,
    tokens: u16,
) -> Result<String> {
    let model = config["model"].as_str().unwrap_or_default();
    let mut messages = vec![json!({"role":"system","content":prompt})];
    if let Some(history) = payload["history"].as_array() {
        for item in history.iter().skip(history.len().saturating_sub(8)) {
            let role = item["role"].as_str().unwrap_or_default();
            if matches!(role, "user" | "assistant")
                && let Some(content) = item["content"].as_str().filter(|value| !value.is_empty())
            {
                messages.push(
                    json!({"role":role,"content":content.chars().take(16_384).collect::<String>()}),
                );
            }
        }
    }
    let current = json!({"role":"user","content":message});
    if messages.last() != Some(&current) {
        messages.push(current);
    }
    let temperature = if tokens == 256 { 0.3 } else { 0.7 };
    let body = json!({"model":model,"messages":messages,"max_tokens":tokens,"temperature":temperature,"stream":true});
    let mut headers = headers(config)?;
    if let Some((_, value)) = headers.iter_mut().find(|(name, _)| name == "accept") {
        *value = "text/event-stream, application/json".to_owned();
    }
    let response = provider_http::request(
        &endpoint(config, provider, "chat/completions")?,
        &headers,
        Some(&body.to_string()),
        Duration::from_secs(25),
    )
    .await?;
    ensure!(
        (200..300).contains(&response.status),
        "Provider rejected assistant request"
    );
    completion_text(&response.data)
}

fn completion_text(bytes: &[u8]) -> Result<String> {
    let text = std::str::from_utf8(bytes)?
        .trim_start_matches('\u{feff}')
        .trim();
    let mut content = String::new();
    if text.starts_with('{') {
        let result: Value = serde_json::from_str(text)?;
        ensure!(
            result["error"].is_null(),
            "Assistant provider returned an error"
        );
        content.push_str(
            result["choices"][0]["message"]["content"]
                .as_str()
                .unwrap_or_default(),
        );
    } else {
        let mut data = String::new();
        for line in text.lines().chain([""]) {
            if let Some(payload) = line.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(payload.strip_prefix(' ').unwrap_or(payload));
            } else if line.trim().is_empty() && !data.is_empty() {
                if data.trim() == "[DONE]" {
                    break;
                }
                let event: Value = serde_json::from_str(&data)?;
                ensure!(
                    event["error"].is_null(),
                    "Assistant provider returned an error"
                );
                if let Some(delta) = event["choices"][0]["delta"]["content"].as_str() {
                    content.push_str(delta);
                }
                data.clear();
            }
        }
    }
    let content = content.trim();
    ensure!(
        !content.is_empty(),
        "Provider returned no assistant response"
    );
    Ok(content.to_owned())
}

#[cfg(test)]
#[test]
fn completion_reads_sse_and_non_streaming_provider_responses() {
    let stream = concat!(
        ": heartbeat\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"试听\"}}]}\r\n\r\n",
        "event: message\r\n",
        "data: {\"choices\":[{\"delta\":\r\n",
        "data: {\"content\":\"素材\"}}]}\r\n\r\n",
        "data: [DONE]\r\n\r\n"
    );
    assert_eq!(completion_text(stream.as_bytes()).unwrap(), "试听素材");
    assert_eq!(
        completion_text(br#"{"choices":[{"message":{"content":"preview"}}]}"#).unwrap(),
        "preview"
    );
    assert!(completion_text(br#"data: {"error":{"message":"provider error"}}"#).is_err());
}
