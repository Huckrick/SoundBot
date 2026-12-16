// SPDX-License-Identifier: GPL-3.0-or-later

use std::future::Future;
use std::io::{self, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, ensure};
use futures_util::StreamExt;
use futures_util::future::{Either, select};
use http_body_util::{BodyExt, Full, Limited, StreamBody, combinators::UnsyncBoxBody};
use hyper::body::{Body, Bytes, Frame, Incoming};
use hyper::header::{
    ACCEPT_RANGES, ACCESS_CONTROL_ALLOW_ORIGIN, AUTHORIZATION, CACHE_CONTROL, CONTENT_LENGTH,
    CONTENT_RANGE, CONTENT_TYPE, HeaderValue, ORIGIN, RANGE, VARY,
};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio_util::io::ReaderStream;
use url::form_urlencoded;

use crate::audio;
use crate::catalog::{Catalog, Search};
use crate::library::Library;
use crate::native_api::Native;

pub struct Server {
    catalog: Catalog,
    token: String,
    fast: Arc<Semaphore>,
    media: Arc<Semaphore>,
    middleware: Arc<Semaphore>,
    editors: Arc<Semaphore>,
    native: Option<Native>,
    automation: Option<crate::automation::Automation>,
}

pub(crate) type Reply = Response<UnsyncBoxBody<Bytes, io::Error>>;

pub(crate) fn native_runtime() -> &'static str {
    static RUNTIME: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
    RUNTIME.get_or_init(|| {
        if std::env::current_exe().is_ok_and(|exe| exe.with_file_name("rust-native.json").is_file()) {
            "rust-native"
        } else {
            "rust-native-preview"
        }
    })
}


impl Server {
    pub fn new(catalog: Catalog, token: String) -> Result<Self> {
        ensure!(!token.is_empty(), "A desktop token is required");
        Ok(Self {
            catalog,
            token,
            fast: Arc::new(Semaphore::new(32)),
            media: Arc::new(Semaphore::new(8)),
            middleware: Arc::new(Semaphore::new(8)),
            editors: Arc::new(Semaphore::new(4)),
            native: None,
            automation: None,
        })
    }

    pub fn new_native(library: Library, token: String) -> Result<Self> {
        if native_runtime() == "rust-native" {
            crate::ffmpeg::require_runtime()?;
        }
        let catalog = Catalog::live(library.database(), library.ucs.clone());
        let mut server = Self::new(catalog.clone(), token)?;
        server.automation = Some(crate::automation::Automation::start(
            library.clone(),
            catalog,
        )?);
        server.native = Some(Native::start(library)?);
        Ok(server)
    }

    pub fn publish_automation(&self, port: u16) -> Result<()> {
        if let Some(automation) = &self.automation {
            automation.publish(port)?;
        }
        Ok(())
    }

    pub async fn listen(
        self,
        listener: TcpListener,
        shutdown: impl Future<Output = ()>,
    ) -> Result<()> {
        let state = Arc::new(self);
        let connections = Arc::new(Semaphore::new(64));
        let mut tasks = JoinSet::new();
        let mut shutdown = std::pin::pin!(shutdown);
        loop {
            while tasks.try_join_next().is_some() {}
            let (socket, _) = match select(&mut shutdown, Box::pin(listener.accept())).await {
                Either::Left(_) => break,
                Either::Right((accepted, _)) => accepted?,
            };
            let Ok(slot) = Arc::clone(&connections).try_acquire_owned() else {
                continue;
            };
            let state = Arc::clone(&state);
            tasks.spawn(async move {
                let _slot = slot;
                let service = service_fn(|request: Request<Incoming>| async {
                    Ok::<_, std::convert::Infallible>(state.dispatch(request).await)
                });
                let _ = http1::Builder::new()
                    .timer(TokioTimer::new())
                    .header_read_timeout(Duration::from_secs(5))
                    .keep_alive(true)
                    .serve_connection(TokioIo::new(socket), service)
                    .await;
            });
        }
        // Keep shutdown bounded. A SQLite read has its own short busy timeout.
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            while tasks.join_next().await.is_some() {}
        })
        .await;
        tasks.shutdown().await;
        Ok(())
    }

    pub async fn dispatch<B: Body<Data = Bytes>>(&self, request: Request<B>) -> Reply
    where
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let local_document = request
            .headers()
            .get(ORIGIN)
            .is_some_and(|value| value == "null");
        let mut reply = self.route_request(request).await;
        reply
            .headers_mut()
            .insert(VARY, HeaderValue::from_static("Origin"));
        if local_document {
            reply.headers_mut().insert(
                ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("null"),
            );
        }
        reply
    }

    async fn route_request<B: Body<Data = Bytes>>(&self, request: Request<B>) -> Reply
    where
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        if request.method() == Method::GET && request.uri().path() == "/api/v1/health" {
            return reply_json(
                StatusCode::OK,
                json!({
                    "status":"healthy","version":env!("CARGO_PKG_VERSION"),"device":"cpu",
                    "model_loaded":false,"audio_decoder_available":true,
                    "runtime":if self.native.is_some() { native_runtime() } else { "rust-probe" },
                    "wav_preview":true,"read_only":self.native.is_none()
                }),
            );
        }
        let desktop = self.authorized(&request);
        let automation = self.automation.clone().filter(|_| {
            request
                .uri()
                .path()
                .strip_prefix(crate::automation_security::PREFIX)
                .is_some_and(|path| path.starts_with('/'))
        });
        if !desktop && automation.is_none() {
            return error(
                StatusCode::FORBIDDEN,
                "desktop_required",
                "需要 SoundBot 桌面凭据",
            );
        }
        let head = request.method() == Method::HEAD && request.uri().path().ends_with("/source");
        if self.native.is_none() && request.method() != Method::GET && !head {
            return unsupported();
        }
        let req_path = request.uri().path();
        let is_editor = request.method() == Method::POST
            && req_path.starts_with("/api/v1/effects/plugins/")
            && (req_path.ends_with("/edit") || req_path.ends_with("/load-editor"));
        let is_middleware = req_path.starts_with("/api/v1/middleware/")
            || req_path.starts_with("/api/v1/wwise/")
            || req_path.starts_with("/api/v1/ai/");
        let is_media = (req_path.starts_with("/api/v1/files/") && !req_path.ends_with("/source"))
            || req_path == "/api/v1/waveforms/batch"
            || req_path == "/api/v1/preview"
            || req_path == "/api/v1/delivery"
            || req_path.starts_with("/api/v1/render")
            || req_path.starts_with("/api/v1/export")
            || req_path.starts_with("/api/v1/daw/")
            || (req_path.starts_with("/api/v1/effects/plugins") && !is_editor);
        let slot = if is_editor {
            match Arc::clone(&self.editors).try_acquire_owned() {
                Ok(permit) => permit,
                Err(_) => {
                    return error(StatusCode::SERVICE_UNAVAILABLE, "busy", "Rust 预览服务正忙");
                }
            }
        } else {
            let (pool, wait) = if is_middleware {
                (&self.middleware, Duration::from_secs(5))
            } else if is_media {
                (&self.media, Duration::from_secs(15))
            } else {
                (&self.fast, Duration::from_secs(5))
            };
            match tokio::time::timeout(wait, Arc::clone(pool).acquire_owned()).await {
                Ok(Ok(permit)) => permit,
                _ => return error(StatusCode::SERVICE_UNAVAILABLE, "busy", "Rust 预览服务正忙"),
            }
        };
        let (parts, body) = request.into_parts();
        let payload = if matches!(parts.method, Method::POST | Method::PUT | Method::PATCH) {
            let Ok(bytes) = Limited::new(body, 512 * 1024).collect().await else {
                return error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "invalid_request",
                    "请求内容过大",
                );
            };
            let bytes = bytes.to_bytes();
            if bytes.is_empty() {
                Value::Null
            } else {
                let Ok(value) = serde_json::from_slice(&bytes) else {
                    return invalid_request();
                };
                value
            }
        } else {
            Value::Null
        };
        let catalog = self.catalog.clone();
        let native = self.native.clone();
        match tokio::task::spawn_blocking(move || {
            let _slot = slot;
            if let Some(automation) = automation {
                return automation.route(
                    &parts.method,
                    &parts.uri,
                    &parts.headers,
                    desktop,
                    payload,
                );
            }
            if let Some(native) = &native
                && let Some(reply) =
                    native.route(&catalog, &parts.method, &parts.uri, &parts.headers, payload)
            {
                return reply;
            }
            if parts.method != Method::GET && !head {
                return unsupported();
            }
            route(&catalog, &parts.uri, &parts.headers, head)
        })
        .await
        {
            Ok(response) => response,
            Err(_) => error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "Rust 预览服务请求失败",
            ),
        }
    }

    fn authorized<B>(&self, request: &Request<B>) -> bool {
        // Accept only the private Electron header. Bearer credentials belong
        // to the existing MCP/REST authorization boundary.
        if request.headers().contains_key(AUTHORIZATION) {
            return false;
        }
        let Some(supplied) = request.headers().get("x-soundbot-ipc") else {
            return false;
        };
        let raw = supplied.as_bytes();
        if raw.len() != self.token.len() {
            return false;
        }
        raw.iter()
            .zip(self.token.bytes())
            .fold(0_u8, |diff, (a, b)| diff | (a ^ b))
            == 0
    }
}

fn route(catalog: &Catalog, uri: &hyper::Uri, headers: &hyper::HeaderMap, head: bool) -> Reply {
    let parts: Vec<_> = uri.path().split('/').collect();
    let result = match parts.as_slice() {
        ["", "api", "v1", "projects"] => catalog.projects(),
        ["", "api", "v1", "jobs", "active"] => Ok(json!([])),
        ["", "api", "v1", "projects", project, "catalog"] => {
            let params = parameters(uri);
            let search = match deserialize_query::<Search>(params) {
                Ok(value) if value.q.chars().count() <= 300 => value,
                _ => return invalid_request(),
            };
            match catalog.project_exists(project) {
                Ok(true) => catalog.find(project, &search),
                Ok(false) => return missing_project(),
                Err(error) => Err(error),
            }
        }
        ["", "api", "v1", "projects", project, "catalog", "folders"] => {
            let params = parameters(uri);
            let query = params["q"].as_str().map(str::trim).filter(|q| !q.is_empty());
            let folder = params["folder"]
                .as_str()
                .map(|path| path.replace('\\', "/"));
            match catalog.project_exists(project) {
                Ok(true) => match query {
                    Some(q) if q.chars().count() <= 200 => catalog.search_folders(project, q),
                    Some(_) => return invalid_request(),
                    None => catalog.folders(project, folder),
                },
                Ok(false) => return missing_project(),
                Err(error) => Err(error),
            }
        }
        ["", "api", "v1", "files", id, "stream"] => return preview(catalog, id, uri),
        ["", "api", "v1", "files", id, "waveform"] => {
            return wav_resource(catalog, id, uri, |path| match audio::waveform(path) {
                Ok((peaks, spec, frames)) => reply_json(
                    StatusCode::OK,
                    json!({
                        "file_id":id,"peaks":peaks,
                        "duration":f64::from(frames) / f64::from(spec.sample_rate),
                        "sample_rate":spec.sample_rate,"channels":spec.channels,"cached":false
                    }),
                ),
                Err(_) => error(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "audio_preview_failed",
                    "无法读取该 WAV 波形",
                ),
            });
        }
        ["", "api", "v1", "files", id, "source"] => {
            return wav_resource(catalog, id, uri, |path| {
                source(
                    path,
                    headers.get(RANGE).and_then(|value| value.to_str().ok()),
                    head,
                )
            });
        }
        _ => return unsupported(),
    };
    match result {
        Ok(value) => reply_json(StatusCode::OK, value),
        Err(error_value) => {
            eprintln!("Catalog request failed: {error_value}");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "无法读取库快照",
            )
        }
    }
}

fn parameters(uri: &hyper::Uri) -> Value {
    let values = form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        .map(|(key, value)| {
            let parsed = match key.as_ref() {
                "favorite" | "include_total" => value.parse::<bool>().ok().map(Value::from),
                "channels" | "limit" | "sample_rate" => value.parse::<i64>().ok().map(Value::from),
                "min_duration" | "max_duration" => value.parse::<f64>().ok().map(Value::from),
                _ => None,
            };
            (
                key.into_owned(),
                parsed.unwrap_or_else(|| Value::String(value.into_owned())),
            )
        })
        .collect();
    Value::Object(values)
}

fn deserialize_query<T: serde::de::DeserializeOwned>(params: Value) -> Result<T> {
    Ok(serde_json::from_value(params)?)
}

fn preview(catalog: &Catalog, id: &str, uri: &hyper::Uri) -> Reply {
    let params = parameters(uri);
    let parse = |key: &str, default| match params.get(key) {
        None => Some(default),
        Some(value) => value.as_str()?.parse::<f64>().ok(),
    };
    let (Some(offset), Some(duration)) = (parse("offset", 0.0), parse("duration", 6.0)) else {
        return invalid_request();
    };
    wav_resource(catalog, id, uri, |path| {
        match audio::preview(path, offset, duration) {
            Ok(bytes) => response(StatusCode::OK, "audio/wav", Bytes::from(bytes)),
            Err(_) => error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "audio_preview_failed",
                "无法读取该 WAV 区间",
            ),
        }
    })
}

fn wav_resource(
    catalog: &Catalog,
    id: &str,
    uri: &hyper::Uri,
    serve: impl FnOnce(&Path) -> Reply,
) -> Reply {
    let params = parameters(uri);
    let Some(project) = params["project_id"].as_str() else {
        return invalid_request();
    };
    match catalog.wav_path(project, id) {
        Ok(Some(path)) => serve(&path),
        Ok(None) => error(StatusCode::NOT_FOUND, "file_not_found", "WAV 素材不可用"),
        Err(error_value) => {
            eprintln!("Preview lookup failed: {error_value}");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "无法读取素材",
            )
        }
    }
}

fn source(path: &Path, range: Option<&str>, head: bool) -> Reply {
    asset_source(path, range, head, "audio/wav")
}

pub(crate) fn asset_source(
    path: &Path,
    range: Option<&str>,
    head: bool,
    mime: &'static str,
) -> Reply {
    match open_source(path, range, head, mime) {
        Ok(reply) => reply,
        Err(_) => error(StatusCode::NOT_FOUND, "file_not_found", "WAV 素材不可用"),
    }
}

fn open_source(path: &Path, range: Option<&str>, head: bool, mime: &'static str) -> Result<Reply> {
    let mut file = std::fs::File::open(path)?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "Not a regular WAV file");
    let size = metadata.len();
    let (start, end) = match byte_range(range, size) {
        Some(bounds) => bounds,
        None => {
            let mut reply = error(
                StatusCode::RANGE_NOT_SATISFIABLE,
                "invalid_range",
                "无效的 WAV 文件范围",
            );
            reply
                .headers_mut()
                .insert(CONTENT_RANGE, format!("bytes */{size}").parse()?);
            return Ok(reply);
        }
    };
    let length = end - start;
    let mut reply = Response::builder()
        .status(if range.is_some() {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        })
        .header(CONTENT_TYPE, mime)
        .header(CACHE_CONTROL, "no-store")
        .header(ACCEPT_RANGES, "bytes")
        .header(CONTENT_LENGTH, length);
    if range.is_some() {
        reply = reply.header(CONTENT_RANGE, format!("bytes {start}-{}/{size}", end - 1));
    }
    let body = if head {
        empty_body()
    } else {
        file.seek(SeekFrom::Start(start))?;
        let stream =
            ReaderStream::with_capacity(tokio::fs::File::from_std(file).take(length), 64 * 1024)
                .map(|packet| packet.map(Frame::data));
        StreamBody::new(stream).boxed_unsync()
    };
    Ok(reply.body(body)?)
}

fn byte_range(range: Option<&str>, size: u64) -> Option<(u64, u64)> {
    let Some(range) = range else {
        return Some((0, size));
    };
    let (start, end) = range.strip_prefix("bytes=")?.split_once('-')?;
    if start.is_empty() {
        let suffix = end.parse::<u64>().ok()?.min(size);
        return (suffix > 0).then_some((size - suffix, size));
    }
    let start = start.parse::<u64>().ok()?;
    let end = if end.is_empty() {
        size
    } else {
        end.parse::<u64>().ok()?.saturating_add(1).min(size)
    };
    (start < end).then_some((start, end))
}

fn empty_body() -> UnsyncBoxBody<Bytes, io::Error> {
    Full::new(Bytes::new())
        .map_err(|never| match never {})
        .boxed_unsync()
}

pub(crate) fn invalid_request() -> Reply {
    error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "请求参数无效",
    )
}

pub(crate) fn missing_project() -> Reply {
    error(StatusCode::NOT_FOUND, "library_not_found", "音效库不存在")
}

fn unsupported() -> Reply {
    error(
        StatusCode::NOT_IMPLEMENTED,
        "rust_probe_unsupported",
        "Rust 预览暂未支持此操作",
    )
}

pub(crate) fn error(status: StatusCode, code: &str, message: &str) -> Reply {
    reply_json(
        status,
        json!({"code":code,"message":message,"retryable":status == StatusCode::SERVICE_UNAVAILABLE,"details":{}}),
    )
}

pub(crate) fn reply_json(status: StatusCode, value: Value) -> Reply {
    response(status, "application/json", Bytes::from(value.to_string()))
}

pub(crate) fn response(status: StatusCode, content_type: &'static str, bytes: Bytes) -> Reply {
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, content_type)
        .header(CACHE_CONTROL, "no-store")
        .body(
            Full::new(bytes)
                .map_err(|never| match never {})
                .boxed_unsync(),
        )
        .expect("static response headers")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_byte_ranges_are_bounded() {
        assert_eq!(byte_range(None, 80), Some((0, 80)));
        assert_eq!(byte_range(Some("bytes=0-0"), 80), Some((0, 1)));
        assert_eq!(byte_range(Some("bytes=2-"), 80), Some((2, 80)));
        assert_eq!(byte_range(Some("bytes=-2"), 80), Some((78, 80)));
        assert_eq!(byte_range(Some("bytes=-200"), 80), Some((0, 80)));
        assert_eq!(byte_range(Some("bytes=80-99"), 80), None);
        assert_eq!(byte_range(Some("bytes=0-1,4-5"), 80), None);
    }

    #[test]
    #[ignore = "requires a Python-generated SoundBot v9 fixture; use check_rust_backend.py --cargo"]
    fn shared_snapshot_http_contract() {
        let db = crate::required_path("SOUNDBOT_RUST_SNAPSHOT").unwrap();
        let assets = crate::required_path("SOUNDBOT_RUST_AUDIO_ROOT").unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let server =
                Server::new(Catalog::open(&db, &assets).unwrap(), "fixture".to_owned()).unwrap();
            let make_request = |method: Method, uri: &str| {
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header("x-soundbot-ipc", "fixture")
                    .header(ORIGIN, "null")
            };
            let path = "/api/v1/projects/default/catalog?q=metal&limit=1";
            let denied = server
                .dispatch(
                    Request::builder()
                        .uri(path)
                        .body(Full::new(Bytes::new()))
                        .unwrap(),
                )
                .await;
            assert_eq!(denied.status(), StatusCode::FORBIDDEN);
            let first = server
                .dispatch(
                    make_request(Method::GET, path)
                        .body(Full::new(Bytes::new()))
                        .unwrap(),
                )
                .await;
            assert_eq!(first.status(), StatusCode::OK);
            assert_eq!(first.headers()[ACCESS_CONTROL_ALLOW_ORIGIN], "null");
            let first: Value =
                serde_json::from_slice(&first.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            let next = serde_json::to_string(&first["next_cursor"]).unwrap();
            assert!(first["next_cursor"].is_array());
            let encoded: String = form_urlencoded::byte_serialize(next.as_bytes()).collect();
            let next_path = format!("{path}&cursor={encoded}");
            let page = server
                .dispatch(
                    make_request(Method::GET, &next_path)
                        .body(Full::new(Bytes::new()))
                        .unwrap(),
                )
                .await;
            assert_eq!(page.status(), StatusCode::OK);
            let page: Value =
                serde_json::from_slice(&page.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert!(page["next_cursor"].is_null());
            assert_ne!(page["files"][0]["id"], first["files"][0]["id"]);

            let asset = first["files"][0]["id"].as_str().unwrap();
            let waveform = format!("/api/v1/files/{asset}/waveform?project_id=default");
            let waveform = server
                .dispatch(
                    make_request(Method::GET, &waveform)
                        .body(Full::new(Bytes::new()))
                        .unwrap(),
                )
                .await;
            assert_eq!(waveform.status(), StatusCode::OK);
            let waveform: Value =
                serde_json::from_slice(&waveform.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert_eq!(waveform["peaks"].as_array().unwrap().len(), 2000);
            let source = format!("/api/v1/files/{asset}/source?project_id=default");
            let response = server
                .dispatch(
                    make_request(Method::GET, &source)
                        .header(RANGE, "bytes=0-3")
                        .body(Full::new(Bytes::new()))
                        .unwrap(),
                )
                .await;
            assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(response.headers()[CONTENT_LENGTH], "4");
            assert_eq!(
                response.into_body().collect().await.unwrap().to_bytes(),
                "RIFF"
            );
            let head = server
                .dispatch(
                    make_request(Method::HEAD, &source)
                        .body(Full::new(Bytes::new()))
                        .unwrap(),
                )
                .await;
            assert_eq!(head.status(), StatusCode::OK);
            assert!(
                head.into_body()
                    .collect()
                    .await
                    .unwrap()
                    .to_bytes()
                    .is_empty()
            );
        });
    }
}
