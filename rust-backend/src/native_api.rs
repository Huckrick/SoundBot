// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::Path;
use std::sync::mpsc::{self, SyncSender};

use anyhow::Result;
use hyper::{HeaderMap, Method, StatusCode, Uri, header::RANGE};
use serde_json::{Value, json};

use crate::catalog::Catalog;
use crate::library::Library;
use crate::server::{Reply, error, invalid_request, missing_project, reply_json};

#[derive(Clone)]
pub struct Native {
    library: Library,
    wake: SyncSender<()>,
    media: crate::native_media::Media,
    assistant: crate::assistant::Assistant,
    middleware: crate::middleware::Middleware,
    vst: crate::vst::Vst,
    preview_warnings: crate::preview_warnings::Warnings,
}

impl Native {
    pub fn start(library: Library) -> Result<Self> {
        let (wake, receiver) = mpsc::sync_channel(1);
        let jobs = library.clone();
        std::thread::Builder::new()
            .name("soundbot-jobs".into())
            .spawn(move || {
                while receiver.recv().is_ok() {
                    loop {
                        match jobs.pending() {
                            Ok(Some(job)) => {
                                if let Err(error) = jobs.run_job(&job) {
                                    eprintln!("Catalog job interrupted: {error}");
                                }
                            }
                            Ok(None) => break,
                            Err(error) => {
                                eprintln!("Could not read the import queue: {error}");
                                break;
                            }
                        }
                    }
                }
            })?;
        let media = crate::native_media::Media::new(library.clone());
        let profile = library
            .database()
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| anyhow::anyhow!("Missing SoundBot data directory"))?;
        let assistant = crate::assistant::Assistant::open(profile.join("ai_config.json"))?;
        let middleware = crate::middleware::Middleware::new(library.clone());
        let vst = crate::vst::Vst::new(library.clone())?;
        Ok(Self {
            library,
            wake,
            media,
            assistant,
            middleware,
            vst,
            preview_warnings: Default::default(),
        })
    }

    pub fn route(
        &self,
        catalog: &Catalog,
        method: &Method,
        uri: &Uri,
        headers: &HeaderMap,
        payload: Value,
    ) -> Option<Reply> {
        if let Some(action) = uri.path().strip_prefix("/api/v1/ai/") {
            return Some(self.assistant.route(catalog, method, action, payload));
        }
        if let Some(action) = uri.path().strip_prefix("/api/v1/effects/") {
            return Some(self.vst.route(method, action, payload));
        }
        if let Some(action) = uri.path().strip_prefix("/api/v1/middleware/") {
            return Some(self.middleware.route(catalog, method, action, payload));
        }
        if let Some(action) = uri.path().strip_prefix("/api/v1/wwise/") {
            let mut payload = payload;
            if action == "connect" {
                if payload.is_null() {
                    payload = json!({});
                }
                payload["host"] = json!("wwise");
            }
            return Some(self.middleware.route(catalog, method, action, payload));
        }
        let path: Vec<_> = uri.path().split('/').collect();
        let result = match (method, path.as_slice()) {
            (&Method::GET, ["", "api", "v1", "preview", request_id, "warnings"]) => {
                return Some(reply_json(
                    StatusCode::OK,
                    json!({"plugins":self.preview_warnings.take(request_id)}),
                ));
            }
            (&Method::GET | &Method::POST, ["", "api", "v1", "cleanup"]) => {
                let selected = if method == Method::POST {
                    let Some(paths) = payload["paths"]
                        .as_array()
                        .filter(|paths| paths.len() <= 2048)
                    else {
                        return Some(invalid_request());
                    };
                    let Some(paths) = paths
                        .iter()
                        .map(Value::as_str)
                        .collect::<Option<std::collections::HashSet<_>>>()
                    else {
                        return Some(invalid_request());
                    };
                    Some(paths)
                } else {
                    None
                };
                return Some(
                    match crate::cleanup::collect(&self.library, &self.media, selected.as_ref()) {
                        Ok(value) => reply_json(StatusCode::OK, value),
                        Err(failure) => unexpected(failure),
                    },
                );
            }
            (
                &Method::GET | &Method::HEAD,
                [
                    "",
                    "api",
                    "v1",
                    "files",
                    asset,
                    mode @ ("artwork" | "details" | "playback-source" | "loudness" | "source"
                    | "stream" | "waveform"),
                ],
            ) if *method == Method::GET || *mode == "source" => {
                let query: std::collections::HashMap<_, _> =
                    url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
                        .collect();
                let Some(project) = query.get("project_id") else {
                    return Some(invalid_request());
                };
                if *mode == "waveform" {
                    if query.contains_key("start") || query.contains_key("end") {
                        let Some(start) = query
                            .get("start")
                            .and_then(|value| value.parse::<f64>().ok())
                        else {
                            return Some(invalid_request());
                        };
                        let Some(end) = query
                            .get("end")
                            .and_then(|value| value.parse::<f64>().ok())
                        else {
                            return Some(invalid_request());
                        };
                        let points = match query.get("points") {
                            Some(value) => match value.parse::<usize>() {
                                Ok(count) => count,
                                Err(_) => return Some(invalid_request()),
                            },
                            None => 2000,
                        };
                        return Some(
                            self.media
                                .waveform_region(catalog, project, asset, start, end, points),
                        );
                    }
                    return Some(self.media.waveform(catalog, project, asset));
                }
                match catalog.asset_path(project, asset) {
                    Ok(Some(path)) => match *mode {
                        "source" => {
                            return Some(crate::server::asset_source(
                                &path,
                                headers.get(RANGE).and_then(|value| value.to_str().ok()),
                                *method == Method::HEAD,
                                crate::import::mime_type(&path)
                                    .unwrap_or("application/octet-stream"),
                            ));
                        }
                        "stream" => {
                            let offset = match query.get("offset").map(|value| value.parse::<f64>())
                            {
                                Some(Ok(value)) => value,
                                None => 0.0,
                                Some(Err(_)) => return Some(invalid_request()),
                            };
                            return Some(crate::native_media::stream(path, offset));
                        }
                        "artwork" => return Some(crate::native_media::artwork(&path)),
                        "details" => crate::native_media::details(&path),
                        "loudness" => match crate::ffmpeg::loudness_detailed(&path) {
                            Ok(levels) => Ok(levels),
                            Err(error_value) => {
                                eprintln!("Native loudness analysis failed: {error_value:#}");
                                return Some(error(
                                    StatusCode::UNPROCESSABLE_ENTITY,
                                    "loudness_unavailable",
                                    "无法分析原文件",
                                ));
                            }
                        },
                        _ => match self.media.playback_source(asset, &path) {
                            Ok(source) => Ok(source),
                            Err(failure) => {
                                eprintln!("Cannot prepare native playback: {failure:#}");
                                return Some(error(
                                    StatusCode::UNPROCESSABLE_ENTITY,
                                    "playback_transcode_failed",
                                    "无法准备试听音频",
                                ));
                            }
                        },
                    },
                    Ok(None) => {
                        return Some(error(
                            StatusCode::NOT_FOUND,
                            "file_not_found",
                            "音频源不可用",
                        ));
                    }
                    Err(error) => Err(error),
                }
            }
            (&Method::POST, ["", "api", "v1", "waveforms", "batch"]) => {
                return Some(self.media.waveform_batch(catalog, payload));
            }
            (&Method::GET, ["", "api", "v1", "runtime", "capabilities"]) => {
                return Some(reply_json(
                    StatusCode::OK,
                    json!({
                        "status":"ready", "version":env!("CARGO_PKG_VERSION"),
                        "audio_decoder":{"available":true,"backend":"rust","version":env!("CARGO_PKG_VERSION")},
                        "semantic_search":{"available":false},
                        "supported_audio_extensions":crate::import::native_extensions(),
                        "runtime":crate::server::native_runtime(),
                        "catalog":true,"file_management":true,"database_upgrades":true,"audio_editor":true,
                        "mcp":true,"assistant":true,"artwork":crate::ffmpeg::available().unwrap_or(false),
                        "vst3":true,"middleware":true,"fmod":true,"cri":true,"audiomesh":true,"wwise":true,
                    }),
                ));
            }
            (&Method::GET, ["", "api", "v1", "jobs", "active"]) => {
                self.library.active_jobs().map(Value::Array)
            }
            (&Method::GET, ["", "api", "v1", "projects", project]) => {
                return Some(project_reply(self.library.project(project)));
            }
            (&Method::POST, ["", "api", "v1", "projects", project, "switch"]) => {
                return Some(project_reply(self.library.switch_project(project)));
            }
            (&Method::PUT, ["", "api", "v1", "projects", project]) => {
                return Some(change_reply(
                    self.library.edit_project(project, &payload),
                    "project_not_found",
                    "音效库不存在",
                ));
            }
            (&Method::DELETE, ["", "api", "v1", "projects", project]) => {
                return Some(change_reply(
                    self.library.detach_project(project),
                    "project_not_found",
                    "音效库不存在",
                ));
            }
            (&Method::PUT, ["", "api", "v1", "projects", project, "folders", group]) => {
                let before = catalog.data_version();
                let res = self.library.edit_group(project, group, &payload);
                if matches!(res, Ok(true)) {
                    catalog.mark_tag_folders_changed(before, catalog.data_version(), project);
                }
                return Some(change_reply(res, "folder_not_found", "分组不存在"));
            }
            (&Method::DELETE, ["", "api", "v1", "projects", project, "folders", group]) => {
                let before = catalog.data_version();
                let res = self.library.detach_group(project, group);
                if matches!(res, Ok(true)) {
                    catalog.mark_tag_folders_changed(before, catalog.data_version(), project);
                }
                return Some(change_reply(res, "folder_not_found", "分组不存在"));
            }
            (&Method::DELETE, ["", "api", "v1", "projects", project, "sources", source]) => {
                match self.library.detach_source(project, source) {
                    Ok(Some(removed)) => Ok(json!({"removed":removed})),
                    Ok(None) => {
                        return Some(error(
                            StatusCode::NOT_FOUND,
                            "source_not_found",
                            "来源目录不存在",
                        ));
                    }
                    Err(error) => Err(error),
                }
            }
            (
                &Method::POST,
                [
                    "",
                    "api",
                    "v1",
                    "projects",
                    project,
                    "catalog",
                    "tag-folders",
                ],
            ) => {
                let Some(name) = payload["name"].as_str() else {
                    return Some(invalid_request());
                };
                let before = catalog.data_version();
                let reply = match self.library.add_tag_folder(project, name) {
                    Ok(Some(folder)) => {
                        catalog.mark_tag_folders_changed(before, catalog.data_version(), project);
                        reply_json(StatusCode::CREATED, folder)
                    }
                    Ok(None) => error(
                        StatusCode::CONFLICT,
                        "tag_folder_name_exists",
                        "同名标签夹已存在",
                    ),
                    Err(error) => unexpected(error),
                };
                return Some(reply);
            }
            (
                &Method::PATCH,
                [
                    "",
                    "api",
                    "v1",
                    "projects",
                    project,
                    "catalog",
                    "tag-folders",
                    folder,
                ],
            ) => {
                let Some(name) = payload["name"].as_str() else {
                    return Some(invalid_request());
                };
                let before = catalog.data_version();
                let reply = match self.library.rename_tag_folder(project, folder, name) {
                    Ok(Some(Value::Null)) => error(
                        StatusCode::NOT_FOUND,
                        "tag_folder_not_found",
                        "标签夹不存在",
                    ),
                    Ok(Some(updated)) => {
                        catalog.mark_tag_folders_changed(before, catalog.data_version(), project);
                        reply_json(StatusCode::OK, updated)
                    }
                    Ok(None) => error(
                        StatusCode::CONFLICT,
                        "tag_folder_name_exists",
                        "同名标签夹已存在",
                    ),
                    Err(error) => unexpected(error),
                };
                return Some(reply);
            }
            (
                &Method::DELETE,
                [
                    "",
                    "api",
                    "v1",
                    "projects",
                    project,
                    "catalog",
                    "tag-folders",
                    folder,
                ],
            ) => {
                let before = catalog.data_version();
                let res = self.library.detach_tag_folder(project, folder);
                if matches!(res, Ok(true)) {
                    catalog.mark_tag_folders_changed(before, catalog.data_version(), project);
                }
                return Some(tag_change(res));
            }
            (
                &Method::PUT,
                [
                    "",
                    "api",
                    "v1",
                    "projects",
                    project,
                    "catalog",
                    "tag-folder-assignment",
                ],
            ) => {
                let Some(tag) = payload["tag"].as_str() else {
                    return Some(invalid_request());
                };
                let folder = match payload.get("folder_id") {
                    Some(value) if !value.is_null() => match value.as_str() {
                        Some(folder) => Some(folder),
                        None => return Some(invalid_request()),
                    },
                    _ => None,
                };
                let before = catalog.data_version();
                let res = self.library.place_tag(project, tag, folder);
                if matches!(res, Ok(true)) {
                    catalog.mark_tag_folders_changed(before, catalog.data_version(), project);
                }
                return Some(tag_change(res));
            }
            (&Method::POST, ["", "api", "v1", "projects"]) => {
                let Some(name) = payload["name"]
                    .as_str()
                    .filter(|name| !name.trim().is_empty())
                else {
                    return Some(invalid_request());
                };
                self.library
                    .create_project(name, payload["description"].as_str().unwrap_or_default())
            }
            (&Method::POST, ["", "api", "v1", "projects", project, "folders"]) => {
                if payload["name"]
                    .as_str()
                    .is_none_or(|name| name.trim().is_empty())
                {
                    return Some(invalid_request());
                }
                let before = catalog.data_version();
                let res = self.library.create_group(project, &payload);
                if res.is_ok() {
                    catalog.mark_tag_folders_changed(before, catalog.data_version(), project);
                }
                res
            }
            (&Method::POST, ["", "api", "v1", "projects", project, "catalog", "update"]) => {
                let Ok(update) = serde_json::from_value(payload) else {
                    return Some(invalid_request());
                };
                match self.library.update_assets(project, update) {
                    Ok(updated) => Ok(json!({"updated":updated})),
                    Err(error_value) => {
                        eprintln!("Native catalog update rejected: {error_value}");
                        return Some(error(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "invalid_action",
                            "无法更新所选素材",
                        ));
                    }
                }
            }
            (
                &Method::POST,
                [
                    "",
                    "api",
                    "v1",
                    "projects",
                    project,
                    "catalog",
                    action @ ("remove-folder" | "dismiss-folder"),
                ],
            ) => {
                match catalog.project_exists(project) {
                    Ok(true) => {}
                    Ok(false) => return Some(missing_project()),
                    Err(error) => return Some(unexpected(error)),
                }
                let Some(path) = payload["path"].as_str().filter(|path| {
                    path.len() <= 32767 && !path.contains('\0') && Path::new(path).is_absolute()
                }) else {
                    return Some(error(
                        StatusCode::BAD_REQUEST,
                        "invalid_folder_path",
                        "请选择可用的素材目录",
                    ));
                };
                if *action == "remove-folder" {
                    self.library
                        .remove_folder(project, Path::new(path))
                        .map(|removed| json!({"removed":removed}))
                } else {
                    self.library.dismiss_folder(
                        project,
                        Path::new(path),
                        payload["remove_import"].as_bool().unwrap_or(false),
                    )
                }
            }
            (&Method::POST, ["", "api", "v1", "projects", project, "catalog", "relocate"]) => {
                match catalog.project_exists(project) {
                    Ok(true) => {}
                    Ok(false) => return Some(missing_project()),
                    Err(error) => return Some(unexpected(error)),
                }
                let asset = payload["file_id"].as_str().filter(|id| !id.is_empty());
                let source = payload["source_id"].as_str().filter(|id| !id.is_empty());
                let destination = payload["destination"]
                    .as_str()
                    .filter(|path| !path.contains('\0'))
                    .map(Path::new);
                let result = match (asset, source, destination) {
                    (Some(asset), None, Some(target)) if target.is_absolute() => {
                        self.library.relocate_asset(project, asset, target)
                    }
                    (None, Some(source), Some(target)) if target.is_absolute() => {
                        self.library.relocate_source(project, source, target)
                    }
                    _ => {
                        return Some(error(
                            StatusCode::BAD_REQUEST,
                            "invalid_relocation",
                            "请选择素材或来源目录的新位置",
                        ));
                    }
                };
                return Some(match result {
                    Ok(Some(result)) => {
                        if result["job_id"].is_string() {
                            let _ = self.wake.try_send(());
                        }
                        reply_json(StatusCode::OK, result)
                    }
                    Ok(None) => error(
                        StatusCode::CONFLICT,
                        "relocation_conflict",
                        "新位置已有库记录",
                    ),
                    Err(failure) => {
                        eprintln!("Native catalog relocation rejected: {failure}");
                        error(
                            StatusCode::BAD_REQUEST,
                            "invalid_relocation",
                            "素材或来源目录的新位置不可用",
                        )
                    }
                });
            }
            (&Method::GET, ["", "api", "v1", "jobs", job]) => {
                return Some(job_reply(self.library.job(job)));
            }
            (&Method::DELETE, ["", "api", "v1", "jobs", job]) => {
                return Some(job_reply(self.library.cancel(job)));
            }
            (&Method::POST, ["", "api", "v1", "jobs", job, "resume"]) => {
                match self.library.resume(job) {
                    Ok(true) => {
                        let _ = self.wake.try_send(());
                        Ok(json!({"job_id":job}))
                    }
                    Ok(false) => {
                        return Some(error(
                            StatusCode::CONFLICT,
                            "job_not_resumable",
                            "此任务无法继续",
                        ));
                    }
                    Err(error) => Err(error),
                }
            }
            (&Method::POST, ["", "api", "v1", "jobs", job, "retry"]) => {
                match self.library.retry(job) {
                    Ok(Some(job_id)) => {
                        let _ = self.wake.try_send(());
                        Ok(json!({"job_id":job_id}))
                    }
                    Ok(None) => {
                        return Some(error(
                            StatusCode::CONFLICT,
                            "job_not_retryable",
                            "没有可重试的项目",
                        ));
                    }
                    Err(error) => Err(error),
                }
            }
            (&Method::GET, ["", "api", "v1", "projects", project, "jobs"]) => {
                self.library.project_jobs(project).map(Value::Array)
            }
            (&Method::GET, ["", "api", "v1", "projects", project, "sources"]) => {
                catalog.sources(project)
            }
            (&Method::GET, ["", "api", "v1", "projects", project, "catalog", "facets"]) => {
                catalog.facets(project)
            }
            (
                &Method::GET,
                [
                    "",
                    "api",
                    "v1",
                    "projects",
                    project,
                    "catalog",
                    "items",
                    asset,
                    "groups",
                ],
            ) => catalog.asset_groups(project, asset),
            (&Method::GET, ["", "api", "v1", "projects", project, "index", "status"]) => {
                self.library.index_status(project)
            }
            (&Method::POST, ["", "api", "v1", "projects", project, "index", "rebuild"]) => {
                self.maintenance(project, "keyword_rebuild")
            }
            (
                &Method::POST,
                [
                    "",
                    "api",
                    "v1",
                    "projects",
                    project,
                    "catalog",
                    "refresh-metadata",
                ],
            ) => self.maintenance(project, "metadata_refresh"),
            (
                &Method::GET,
                [
                    "",
                    "api",
                    "v1",
                    "projects",
                    project,
                    "catalog",
                    "items",
                    asset,
                ],
            ) => {
                return Some(match catalog.item(project, asset) {
                    Ok(Some(item)) => reply_json(StatusCode::OK, item),
                    Ok(None) => error(StatusCode::NOT_FOUND, "file_not_found", "素材不存在"),
                    Err(error) => unexpected(error),
                });
            }
            (&Method::POST, ["", "api", "v1", "projects", project, "imports"]) => {
                let Ok(request) = serde_json::from_value(payload) else {
                    return Some(invalid_request());
                };
                match catalog.project_exists(project) {
                    Ok(true) => {}
                    Ok(false) => return Some(missing_project()),
                    Err(error) => return Some(unexpected(error)),
                }
                match self.library.create_import(project, request) {
                    Ok(body) => {
                        let _ = self.wake.try_send(());
                        Ok(body)
                    }
                    Err(error_value) => {
                        eprintln!("Native import request rejected: {error_value}");
                        return Some(error(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "invalid_import",
                            "请选择有效的音频文件或来源目录",
                        ));
                    }
                }
            }
            (
                &Method::POST,
                [
                    "",
                    "api",
                    "v1",
                    "projects",
                    project,
                    "sources",
                    source,
                    "scan",
                ],
            ) => match self.library.scan_source(project, source) {
                Ok(Some(job)) => {
                    let _ = self.wake.try_send(());
                    Ok(json!({"task_id":job,"job_id":job,"project_id":project,"state":"pending"}))
                }
                Ok(None) => {
                    return Some(error(
                        StatusCode::NOT_FOUND,
                        "source_not_found",
                        "来源目录不存在",
                    ));
                }
                Err(error) => Err(error),
            },
            (&Method::POST, ["", "api", "v1", "preview"]) => {
                let has_host_source = payload["tracks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|track| track["clips"].as_array().into_iter().flatten())
                    .any(|clip| {
                        !clip["middleware_token"].is_null() || !clip["wwise_token"].is_null()
                    });
                let source = if has_host_source {
                    match self.middleware.selected() {
                        Ok(selection) => selection,
                        Err(failure) => {
                            eprintln!("Middleware source changed: {failure:#}");
                            return Some(error(
                                StatusCode::UNPROCESSABLE_ENTITY,
                                "source_changed",
                                "源文件已改变，请重新选择",
                            ));
                        }
                    }
                } else {
                    None
                };
                return Some(crate::native_render::preview(
                    catalog,
                    payload,
                    source
                        .as_ref()
                        .map(|source| (source.token.as_str(), source.path.as_path())),
                    &self.preview_warnings,
                ));
            }
            (&Method::POST, ["", "api", "v1", "search"]) => {
                let query = payload["query"].as_str().unwrap_or_default().trim();
                if query.chars().count() > 300 {
                    return Some(invalid_request());
                }
                let project = payload["project_id"].as_str().unwrap_or("default").trim();
                if project.is_empty() {
                    return Some(invalid_request());
                }
                match catalog.project_exists(project) {
                    Ok(true) => {}
                    Ok(false) => return Some(missing_project()),
                    Err(error) => return Some(unexpected(error)),
                }
                let page = payload["page"].as_u64().unwrap_or(1).clamp(1, 10_000);
                let page_size = payload["page_size"]
                    .as_i64()
                    .or_else(|| payload["top_k"].as_i64())
                    .unwrap_or(50)
                    .clamp(1, 200);
                let offset = ((page - 1) * page_size as u64).min(u64::from(u32::MAX)) as u32;
                let search = crate::catalog::Search {
                    q: query.to_owned(),
                    limit: Some(page_size),
                    include_total: Some(true),
                    ..crate::catalog::Search::default()
                };
                catalog.find_page(project, &search, offset).map(|listing| {
                    let results: Vec<_> = listing["files"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|item| {
                            let rank = item["rank"].as_f64().unwrap_or(0.0);
                            let score = if query.is_empty() {
                                1.0
                            } else {
                                let magnitude = rank.abs();
                                magnitude / (1.0 + magnitude)
                            };
                            json!({
                                "audio_file": item,
                                "similarity": score,
                                "metadata": {
                                    "keyword_score": score,
                                    "rank": rank,
                                    "file_id": item["id"],
                                    "sample_rate": item["sample_rate"],
                                    "channels": item["channels"],
                                    "tags": item["tags"]
                                }
                            })
                        })
                        .collect();
                    json!({
                        "results": results,
                        "total": listing["total"],
                        "page": page,
                        "page_size": page_size,
                        "project_id": project
                    })
                })
            }
            (&Method::POST, ["", "api", "v1", "delivery"]) => {
                return Some(crate::native_render::export(catalog, payload));
            }
            _ => return None,
        };
        Some(match result {
            Ok(value) => reply_json(StatusCode::OK, value),
            Err(error) => unexpected(error),
        })
    }

    fn maintenance(&self, project: &str, kind: &str) -> Result<Value> {
        let job = self.library.create_maintenance(project, kind)?;
        let _ = self.wake.try_send(());
        Ok(json!({"job_id":job,"state":"pending"}))
    }
}

fn job_reply(result: Result<Option<Value>>) -> Reply {
    match result {
        Ok(Some(job)) => reply_json(StatusCode::OK, job),
        Ok(None) => error(StatusCode::NOT_FOUND, "job_not_found", "任务不存在"),
        Err(error) => unexpected(error),
    }
}

fn project_reply(result: Result<Option<Value>>) -> Reply {
    match result {
        Ok(Some(project)) => reply_json(StatusCode::OK, project),
        Ok(None) => missing_project(),
        Err(error) => unexpected(error),
    }
}

fn change_reply(result: Result<bool>, code: &str, message: &str) -> Reply {
    match result {
        Ok(true) => reply_json(StatusCode::OK, json!({"success":true})),
        Ok(false) => error(StatusCode::NOT_FOUND, code, message),
        Err(error) => unexpected(error),
    }
}

fn tag_change(result: Result<bool>) -> Reply {
    match result {
        Ok(true) => crate::server::response(
            StatusCode::NO_CONTENT,
            "application/json",
            hyper::body::Bytes::new(),
        ),
        other => change_reply(other, "tag_folder_not_found", "标签夹不存在"),
    }
}

fn unexpected(error_value: anyhow::Error) -> Reply {
    eprintln!("Native backend request failed: {error_value}");
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal_error",
        "无法完成请求",
    )
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    use http_body_util::{BodyExt, Full};
    use hyper::{Request, body::Bytes};
    use uuid::Uuid;

    use super::*;
    use crate::server::Server;
    use crate::sqlite::{Connection, Parameter::Text};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("soundbot-test-{}", Uuid::new_v4().simple()));
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn tone(path: &std::path::Path) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wave = hound::WavWriter::create(path, spec).unwrap();
        for sample in 0..480_i16 {
            wave.write_sample(sample - 240).unwrap();
        }
        wave.finalize().unwrap();
    }

    fn call(method: Method, path: &str, payload: Value) -> Request<Full<Bytes>> {
        Request::builder()
            .method(method)
            .uri(path)
            .header("x-soundbot-ipc", "fixture")
            .body(Full::new(Bytes::from(
                serde_json::to_vec(&payload).unwrap(),
            )))
            .unwrap()
    }

    async fn parse(reply: Reply) -> Value {
        let code = reply.status();
        let data = reply.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(code, StatusCode::OK, "{}", String::from_utf8_lossy(&data));
        serde_json::from_slice(&data).unwrap()
    }

    async fn complete(server: &Server, job: &str) -> Value {
        for _ in 0..200 {
            let status = parse(
                server
                    .dispatch(call(
                        Method::GET,
                        &format!("/api/v1/jobs/{job}"),
                        Value::Null,
                    ))
                    .await,
            )
            .await;
            if !matches!(status["state"].as_str(), Some("pending" | "running")) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("native import job did not finish")
    }

    #[test]
    #[ignore = "requires an XLSX fixture from check_rust_backend.py"]
    fn native_ucs_import_and_search() {
        let sandbox = Fixture::new();
        let profile = sandbox.0.join("profile");
        fs::create_dir(&profile).unwrap();
        let workbook = std::env::var_os("SOUNDBOT_NATIVE_UCS_FIXTURE").unwrap();
        fs::copy(workbook, profile.join("ucs-keywords.xlsx")).unwrap();
        let file = sandbox.0.join("demo_alert.wav");
        tone(&file);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let library = Library::open(&profile).unwrap();
        runtime.block_on(async {
            let server = Server::new_native(library, "fixture".to_owned()).unwrap();
            let imported = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/projects/default/imports",
                        json!({"file_paths":[file]}),
                    ))
                    .await,
            )
            .await;
            let job = complete(&server, imported["job_id"].as_str().unwrap()).await;
            assert_eq!(job["state"], "completed");
            let page = parse(
                server
                    .dispatch(call(
                        Method::GET,
                        "/api/v1/projects/default/catalog?q=%E6%8F%90%E7%A4%BA%E9%9F%B3&ucs=DEMO",
                        Value::Null,
                    ))
                    .await,
            )
            .await;
            assert_eq!(page["files"][0]["filename"], "demo_alert.wav", "{page}");
            assert_eq!(page["files"][0]["ucs"], "DEMO");
            let id = page["files"][0]["id"].as_str().unwrap();
            let reply = server
                .dispatch(call(
                    Method::POST,
                    "/api/v1/preview",
                    json!({"project_id":"default","channels":1,"include_tail":true,
                    "tracks":[{"clips":[{"file_id":id,"duration":0.01,"effects":[{
                        "kind":"reverb","values":{"mix":50,"size":40,"damping":30,"width":50}
                    }]}]}]}),
                ))
                .await;
            assert_eq!(reply.status(), StatusCode::OK);
            assert_eq!(reply.headers()["X-SoundBot-PCM"], "48000/1");
            let mut body = reply.into_body();
            assert!(
                !body
                    .frame()
                    .await
                    .unwrap()
                    .unwrap()
                    .into_data()
                    .unwrap()
                    .is_empty()
            );
            drop(body);
        });
    }

    #[test]
    #[ignore = "requires ValhallaFreqEcho, a desktop session and a built native worker"]
    fn native_installed_vst_render_and_editor() {
        let name =
            std::env::var("SOUNDBOT_TEST_VST_NAME").unwrap_or_else(|_| "ValhallaFreqEcho".into());
        let sandbox = Fixture::new();
        let file = sandbox.0.join("DSP reference.wav");
        tone(&file);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let library = Library::open(&sandbox.0.join("profile")).unwrap();
        let server =
            std::sync::Arc::new(Server::new_native(library.clone(), "fixture".to_owned()).unwrap());
        runtime.block_on(async {
            let list = parse(
                server
                    .dispatch(call(Method::GET, "/api/v1/effects/plugins", Value::Null))
                    .await,
            )
            .await;
            let candidate = list["plugins"]
                .as_array()
                .unwrap()
                .iter()
                .find(|plugin| {
                    plugin["name"]
                        .as_str()
                        .is_some_and(|candidate| candidate.contains(&name))
                })
                .unwrap_or_else(|| panic!("Install the {name} VST3 fixture"))["id"]
                .as_str()
                .unwrap();
            let loaded = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        &format!("/api/v1/effects/plugins/{candidate}/load"),
                        Value::Null,
                    ))
                    .await,
            )
            .await;
            let parameters = loaded["parameters"].as_array().unwrap().len();
            assert!(parameters > 0);
            if name == "ValhallaFreqEcho" {
                assert_eq!(parameters, 9);
            }
            let plugin = loaded["id"].as_str().unwrap();
            let imported = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/projects/default/imports",
                        json!({"file_paths":[file]}),
                    ))
                    .await,
            )
            .await;
            assert_eq!(
                complete(&server, imported["job_id"].as_str().unwrap()).await["state"],
                "completed"
            );
            let page = parse(
                server
                    .dispatch(call(
                        Method::GET,
                        "/api/v1/projects/default/catalog",
                        Value::Null,
                    ))
                    .await,
            )
            .await;
            let asset = page["files"][0]["id"].as_str().unwrap();
            let render = |effects| {
                let server = &server;
                async move {
                    let reply = server.dispatch(call(Method::POST,"/api/v1/preview",json!({
                        "project_id":"default","rate":48000,"channels":2,
                        "tracks":[{"clips":[{"file_id":asset,"duration":0.01,"effects":effects}]}]
                    }))).await;
                    assert_eq!(reply.status(), StatusCode::OK);
                    reply.into_body().collect().await.unwrap().to_bytes()
                }
            };
            let dry = render(json!([])).await;
            let wet = render(json!([{"kind":"vst3","plugin_id":plugin,"values":{}}])).await;
            assert_eq!(dry.len(), wet.len());
            assert_ne!(&dry[44..], &wet[44..]);
            let broken = sandbox.0.join("Unusable.vst3");
            fs::create_dir(&broken).unwrap();
            let broken_id = Uuid::new_v4().simple().to_string();
            library.connect().unwrap().query(
                "INSERT INTO vst_plugins(id,path,name,parameters) VALUES (?,?,'Unusable','[]')",
                &[Text(&broken_id),Text(broken.to_str().unwrap())],
            ).unwrap();
            let request_id = Uuid::new_v4().to_string();
            let preview = json!({"project_id":"default","rate":48000,"channels":2,"request_id":request_id,
                "tracks":[{"clips":[{"file_id":asset,"duration":0.01,
                    "effects":[{"kind":"vst3","plugin_id":broken_id,"values":{}}]}]}]});
            let bypassed = server.dispatch(call(Method::POST, "/api/v1/preview", preview)).await;
            assert_eq!(bypassed.status(), StatusCode::OK);
            assert_eq!(bypassed.into_body().collect().await.unwrap().to_bytes(), dry);
            let warnings = parse(server.dispatch(call(Method::GET,
                &format!("/api/v1/preview/{request_id}/warnings"),Value::Null)).await).await;
            assert!(warnings["plugins"][broken_id.as_str()].is_string());
            let instance = Uuid::new_v4().simple().to_string();
            let scope = format!("/api/v1/effects/editors/{instance}");
            let editor_server = server.clone();
            let request = call(
                Method::POST,
                &format!("/api/v1/effects/plugins/{plugin}/edit"),
                json!({"instance":instance}),
            );
            let editor = tokio::spawn(async move { editor_server.dispatch(request).await });
            loop {
                let status = parse(
                    server
                        .dispatch(call(Method::GET, &scope, Value::Null))
                        .await,
                )
                .await;
                if status["ready"] == true {
                    break;
                }
                assert!(!editor.is_finished(), "Editor closed before becoming ready");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let live = render(json!([{"kind":"vst3","plugin_id":plugin,"plugin_instance":instance,"values":{}}])).await;
            assert_eq!(live.len(), dry.len());
            assert_ne!(&live[44..], &dry[44..]);
            let status = parse(server.dispatch(call(Method::GET, &scope, Value::Null)).await).await;
            assert_eq!(status["rendered_frames"], 480, "preview must render inside the open editor's worker");
            assert_eq!(
                parse(
                    server
                        .dispatch(call(Method::POST, &format!("{scope}/close"), Value::Null))
                        .await
                )
                .await["closed"],
                true
            );
            let result = parse(editor.await.unwrap()).await;
            assert_eq!(result["plugin"]["id"], plugin);
            assert_eq!(result["changed"], false);
        });
    }

    #[test]
    fn native_folder_hosts_render_with_unchanged_originals() {
        let sandbox = Fixture::new();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let library = Library::open(&sandbox.0.join("profile")).unwrap();
        runtime.block_on(async {
            let server = Server::new_native(library, "fixture".to_owned()).unwrap();
            let original = |host: &str, extension: &str| {
                let folder = sandbox.0.join(host);
                fs::create_dir(&folder).unwrap();
                let project = sandbox.0.join(format!("sample.{extension}"));
                fs::write(&project, b"test project").unwrap();
                let source = folder.join("Original.wav");
                tone(&source);
                (folder, project, source)
            };
            for (host, extension) in [("fmod", "fspro"), ("cri", "atmcproject")] {
                let (folder, project, source) = original(host, extension);
                let bytes = fs::read(&source).unwrap();
                let connect = parse(
                    server
                        .dispatch(call(
                            Method::POST,
                            "/api/v1/middleware/connect",
                            json!({
                    "host":host,"project_path":project,"source_directory":folder}),
                        ))
                        .await,
                )
                .await;
                assert_eq!(connect["host"], host);
                let id = connect["sources"][0]["id"].as_str().unwrap();
                let selected = parse(
                    server
                        .dispatch(call(
                            Method::POST,
                            &format!("/api/v1/middleware/sources/{id}/select"),
                            Value::Null,
                        ))
                        .await,
                )
                .await;
                let token = selected["token"].as_str().unwrap();
                let mut plan = json!({"project_id":"default","token":token,"channels":1,
                    "tracks":[{"clips":[{"middleware_token":token,"duration":0.01}]}]});
                let preview = server
                    .dispatch(call(Method::POST, "/api/v1/preview", plan.clone()))
                    .await;
                assert_eq!(preview.status(), StatusCode::OK);
                let delivery = parse(
                    server
                        .dispatch(call(
                            Method::POST,
                            "/api/v1/middleware/deliver",
                            plan.clone(),
                        ))
                        .await,
                )
                .await;
                assert_eq!(delivery["registration"], "pending");
                let output = Path::new(delivery["path"].as_str().unwrap());
                assert_ne!(
                    source.canonicalize().unwrap(),
                    output.canonicalize().unwrap()
                );
                assert_eq!(fs::read(&source).unwrap(), bytes);
                plan["token"] = json!("0".repeat(32));
                let rejected = server
                    .dispatch(call(Method::POST, "/api/v1/middleware/deliver", plan))
                    .await;
                assert_eq!(rejected.status(), StatusCode::UNPROCESSABLE_ENTITY);
            }
        });
    }

    #[test]
    fn native_assistant_redacts_credentials_and_keeps_project_query_when_offline() {
        let sandbox = Fixture::new();
        let data = sandbox.0.join("profile");
        let library = Library::open(&data).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let server=Server::new_native(library,"fixture".to_owned()).unwrap();
            let config=json!({"llm_provider":"custom","llm_config":{"base_url":"http://127.0.0.1:1/v1","model":"fixture",
                "api_key":"temporary-provider-secret","headers":{"X-Api-Key":"temporary-header-secret","X-Client-Name":"SoundBot"}},
                "embedding_provider":"default","embedding_config":{}});
            let saved=parse(server.dispatch(call(Method::POST,"/api/v1/ai/config",config)).await).await;
            assert_eq!(saved["success"],true);
            let public=parse(server.dispatch(call(Method::GET,"/api/v1/ai/config",Value::Null)).await).await;
            let persisted=fs::read_to_string(data.join("ai_config.json")).unwrap();
            for value in [public.to_string(),persisted] {
                assert!(!value.contains("temporary-provider-secret") && !value.contains("temporary-header-secret"));
                assert!(value.contains("X-Client-Name"));
            }
            let chat=server.dispatch(call(Method::POST,"/api/v1/ai/chat",json!({"message":"金属脚步", "catalog_view":true}))).await;
            assert_eq!(chat.status(),StatusCode::OK);
            let data=chat.into_body().collect().await.unwrap().to_bytes();
            let events=std::str::from_utf8(&data).unwrap();
            assert!(events.contains("catalog_query") && events.contains("金属脚步") && events.contains("[DONE]"),"{events}");
        });
    }

    #[test]
    fn native_automation_search_audio_render_and_export() {
        let sandbox = Fixture::new();
        let input = sandbox.0.join("original.wav");
        tone(&input);
        let output = sandbox.0.join("Exports");
        fs::create_dir_all(&output).unwrap();
        let profile = sandbox.0.join("profile");
        let library = Library::open(&profile).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let server = Server::new_native(library, "fixture".to_owned()).unwrap();
            let original = fs::read(&input).unwrap();
            let job = parse(server.dispatch(call(Method::POST, "/api/v1/projects/default/imports", json!({"file_paths":[input]}))).await).await;
            assert_eq!(complete(&server,job["job_id"].as_str().unwrap()).await["state"],"completed");
            let root = "/api/v1/automation";
            let admin = |method,suffix: &str,payload| server.dispatch(call(method,&format!("{root}/admin{suffix}"),payload));
            let created = admin(Method::POST,"/clients",json!({"name":"Contract","library_ids":["default"],"directories":[output]})).await;
            assert_eq!(created.status(), StatusCode::CREATED);
            let client: Value = serde_json::from_slice(&created.into_body().collect().await.unwrap().to_bytes()).unwrap();
            let id = client["id"].as_str().unwrap();
            server.publish_automation(1234).unwrap();
            let credentials = crate::automation_security::discover(&profile,id).unwrap();
            let token = credentials.token;
            let agent = |method,suffix,payload: Value| {
                let body = Full::new(Bytes::from(payload.to_string()));
                let request = Request::builder().method(method).uri(format!("{root}{suffix}"))
                    .header("authorization",format!("Bearer {token}"))
                    .header("x-soundbot-instance", &credentials.instance).body(body).unwrap();
                server.dispatch(request)
            };
            assert_eq!(agent(Method::GET,"/admin/settings",Value::Null).await.status(), StatusCode::FORBIDDEN);
            let context = parse(agent(Method::GET,"/context",Value::Null).await).await;
            let directory = context["output_directories"][0]["id"].as_str().unwrap();
            assert_eq!(context["capabilities"]["render_audition"], true);
            parse(admin(Method::PUT, "/workspace", json!({"library_id":"other","selected_ids":["private"]})).await).await;
            assert!(parse(agent(Method::GET,"/context",Value::Null).await).await["active_focus"].is_null());
            assert!(parse(agent(Method::POST,"/browse",json!({})).await).await["active_focus"].is_null());
            parse(admin(Method::PUT, "/workspace", json!({"library_id":"default","selected_ids":[]})).await).await;
            let search = parse(agent(Method::POST,"/search",json!({"library_id":"default","query":"original"})).await).await;
            let asset = search["files"][0]["id"].as_str().unwrap();
            let workflow = search["workflow_id"].as_str().unwrap();
            assert!(search["files"][0].get("path").is_none());
            let rejected = agent(Method::POST,"/search",json!({"library_id":"forbidden"})).await;
            assert_eq!(rejected.status(), StatusCode::FORBIDDEN);
            let clips = json!([{"asset_id":asset,"duration":0.01}]);
            assert_eq!(agent(Method::POST,"/previews",json!({"library_id":"forbidden","clips":clips})).await.status(),StatusCode::FORBIDDEN);
            assert_eq!(agent(Method::POST,"/previews",json!({"workflow_id":workflow,"library_id":"other","clips":clips})).await.status(),StatusCode::CONFLICT);
            assert_eq!(agent(Method::POST,"/renders",json!({"master_effects":[{"kind":"vst3"}],
                "tracks":[{"clips":[{"file_id":asset,"duration":0.01}]}]})).await.status(),StatusCode::BAD_REQUEST);
            let preview = agent(Method::POST,"/previews",json!({"workflow_id":workflow,"clips":[{"asset_id":asset,"duration":0.01}]})).await;
            assert_eq!(preview.status(),StatusCode::ACCEPTED);
            let pending: Value = serde_json::from_slice(&preview.into_body().collect().await.unwrap().to_bytes()).unwrap();
            let preview_path = format!("/jobs/{}",pending["job_id"].as_str().unwrap());
            let preview = loop {
                let next = parse(agent(Method::GET,&preview_path,Value::Null).await).await;
                if !matches!(next["state"].as_str(), Some("pending" | "running")) { break next; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            assert_eq!(preview["state"],"completed","{preview}");
            let media = format!("/media/{}?workflow_id={workflow}",preview["result"]["previews"][0]["result_id"].as_str().unwrap());
            let audio = agent(Method::GET,&media,Value::Null).await;
            assert_eq!(audio.status(),StatusCode::OK);
            assert_eq!(audio.into_body().collect().await.unwrap().to_bytes().len(),1004);
            let render = json!({"workflow_id":workflow,"idempotency_key":"render-1","channels":1,"bits":16,
                "tracks":[{"clips":[{"file_id":asset,"duration":0.01}]}]});
            let created = agent(Method::POST,"/renders",render.clone()).await;
            assert_eq!(created.status(),StatusCode::ACCEPTED);
            let created: Value = serde_json::from_slice(&created.into_body().collect().await.unwrap().to_bytes()).unwrap();
            let render_path = format!("/jobs/{}",created["job_id"].as_str().unwrap());
            let duplicate = agent(Method::POST,"/renders",render).await;
            let duplicate: Value = serde_json::from_slice(&duplicate.into_body().collect().await.unwrap().to_bytes()).unwrap();
            assert_eq!(duplicate["job_id"],created["job_id"]);
            let render = loop {
                let next = parse(agent(Method::GET,&render_path,Value::Null).await).await;
                if !matches!(next["state"].as_str(), Some("pending" | "running")) { break next; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            assert_eq!(render["state"],"completed","{render}");
            let result = render["result"]["result_id"].as_str().unwrap();
            let export = agent(Method::POST,"/exports",json!({"workflow_id":workflow,"result_id":result,
                "directory_id":directory,"idempotency_key":"export-1","name":"sound.wav"})).await;
            assert_eq!(export.status(),StatusCode::ACCEPTED);
            let export: Value = serde_json::from_slice(&export.into_body().collect().await.unwrap().to_bytes()).unwrap();
            let export_path = format!("/jobs/{}",export["job_id"].as_str().unwrap());
            let export = loop {
                let next = parse(agent(Method::GET,&export_path,Value::Null).await).await;
                if !matches!(next["state"].as_str(), Some("pending" | "running")) { break next; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            assert_eq!(export["state"],"completed","{export}");
            assert!(output.join("sound.wav").is_file());
            assert_eq!(fs::read(&input).unwrap(),original);
            let shown = parse(agent(Method::POST,"/presentation",json!({"workflow_id":workflow,"result_id":result})).await).await;
            let review = parse(admin(Method::GET,&format!("/presentations/{}",shown["presentation_id"].as_str().unwrap()),Value::Null).await).await;
            assert_eq!(review["audio"]["channels"],1);
            parse(admin(Method::DELETE,&format!("/clients/{id}"),Value::Null).await).await;
            assert_eq!(agent(Method::GET,"/context",Value::Null).await.status(),StatusCode::UNAUTHORIZED);
        });
    }

    #[test]
    fn native_stereo_waveform_preserves_channel_balance_and_persists() {
        let sandbox = Fixture::new();
        let stereo_path = sandbox.0.join("panned_stereo.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&stereo_path, spec).unwrap();
        for i in 0..4800 {
            let phase = (i as f32 * 0.1).sin();
            // Hard-left panned signal: left near full scale, right at 10%.
            writer.write_sample((phase * 28_000.0) as i16).unwrap();
            writer.write_sample((phase * 2_800.0) as i16).unwrap();
        }
        writer.finalize().unwrap();
        let profile = sandbox.0.join("profile");
        let library = Library::open(&profile).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let server = Server::new_native(library, "fixture".to_owned()).unwrap();
            let job = parse(server.dispatch(call(Method::POST, "/api/v1/projects/default/imports", json!({"file_paths":[stereo_path]}))).await).await;
            assert_eq!(complete(&server, job["job_id"].as_str().unwrap()).await["state"], "completed");
            let list = parse(server.dispatch(call(Method::GET, "/api/v1/projects/default/catalog", Value::Null)).await).await;
            let id = list["files"][0]["id"].as_str().unwrap();
            let first = parse(server.dispatch(call(Method::GET, &format!("/api/v1/files/{id}/waveform?project_id=default"), Value::Null)).await).await;
            assert_eq!(first["channels"], 2);
            let lanes = first["channel_peaks"].as_array().expect("stereo channel_peaks");
            assert_eq!(lanes.len(), 2);
            let max_l = lanes[0].as_array().unwrap().iter().filter_map(Value::as_f64).fold(0.0_f64, f64::max);
            let max_r = lanes[1].as_array().unwrap().iter().filter_map(Value::as_f64).fold(0.0_f64, f64::max);
            assert!(max_l > 0.9 && max_r < 0.2, "expected L >> R balance, got L={max_l} R={max_r}");
            let batch = parse(server.dispatch(call(Method::POST, "/api/v1/waveforms/batch", json!({"project_id":"default","points":256,"cached_only":true,"file_ids":[id]}))).await).await;
            let item = &batch["items"][0];
            assert_eq!(item["ok"], true);
            assert_eq!(item["channel_peaks"].as_array().unwrap().len(), 2);
            assert_eq!(item["channel_peaks"][0].as_array().unwrap().len(), 256);

            // High-resolution zoomed bipolar region waveform preserves stereo balance and negative/positive troughs.
            let zoomed = parse(
                server
                    .dispatch(call(
                        Method::GET,
                        &format!("/api/v1/files/{id}/waveform?project_id=default&start=0.02&end=0.06&points=256"),
                        Value::Null,
                    ))
                    .await,
            )
            .await;
            assert_eq!(zoomed["bins"], 256);
            assert_eq!(zoomed["envelope"].as_array().unwrap().len(), 512);
            let ch_env = zoomed["channel_envelopes"].as_array().expect("stereo channel_envelopes");
            assert_eq!(ch_env.len(), 2);
            let left_env: Vec<f64> = ch_env[0].as_array().unwrap().iter().filter_map(Value::as_f64).collect();
            let right_env: Vec<f64> = ch_env[1].as_array().unwrap().iter().filter_map(Value::as_f64).collect();
            let left_min = left_env.iter().copied().fold(f64::INFINITY, f64::min);
            let left_max = left_env.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let right_abs = right_env.iter().copied().map(f64::abs).fold(0.0_f64, f64::max);
            assert!(left_min < -0.8 && left_max > 0.8, "expected bipolar sine envelope, got min={left_min} max={left_max}");
            assert!(right_abs < 0.2, "expected L >> R balance in zoomed region, got R={right_abs}");
            assert!(zoomed["raw_max"].as_f64().unwrap() > 0.5);
            let bad = server
                .dispatch(call(
                    Method::GET,
                    &format!("/api/v1/files/{id}/waveform?project_id=default&start=0.06&end=0.02"),
                    Value::Null,
                ))
                .await;
            assert_eq!(bad.status(), StatusCode::UNPROCESSABLE_ENTITY);
        });
    }

    #[test]
    fn native_empowered_mcp_browse_organize_stage_and_source_protection() {
        let sandbox = Fixture::new();
        let lib_dir = sandbox.0.join("SFX_Library").join("Footsteps");
        fs::create_dir_all(&lib_dir).unwrap();
        let input = lib_dir.join("boot_step.wav");
        tone(&input);
        let original = fs::read(&input).unwrap();
        let free_export_dir = sandbox.0.join("ProjectAudio").join("Deliveries");
        let profile = sandbox.0.join("profile");
        let library = Library::open(&profile).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let server = Server::new_native(library, "fixture".to_owned()).unwrap();
            let job = parse(server.dispatch(call(Method::POST, "/api/v1/projects/default/imports", json!({"folder_path": sandbox.0.join("SFX_Library")}))).await).await;
            assert_eq!(complete(&server, job["job_id"].as_str().unwrap()).await["state"], "completed");

            let root = "/api/v1/automation";
            let admin = |method, suffix: &str, payload| server.dispatch(call(method, &format!("{root}/admin{suffix}"), payload));
            let quick = parse(admin(Method::POST, "/quick-enable", json!({"enabled": true})).await).await;
            let client_id = quick["active_client_id"].as_str().unwrap().to_owned();
            server.publish_automation(4321).unwrap();
            let credentials = crate::automation_security::discover(&profile, &client_id).unwrap();
            let agent = |method, suffix, payload: Value| {
                let body = Full::new(Bytes::from(payload.to_string()));
                let request = Request::builder().method(method).uri(format!("{root}{suffix}"))
                    .header("authorization", format!("Bearer {}", credentials.token))
                    .header("x-soundbot-instance", &credentials.instance).body(body).unwrap();
                server.dispatch(request)
            };

            // Ping lights up live presence with clean agent name (no version clutter).
            assert_eq!(agent(Method::POST, "/ping", json!({"client_info":{"name":"Claude","version":"1.0"}})).await.status(), StatusCode::OK);
            let live = parse(admin(Method::GET, "/live", Value::Null).await).await;
            assert_eq!(live["clients"][0]["online"], true);
            assert_eq!(live["clients"][0]["agent"], "Claude");

            // Workspace focus sync propagates into get_context & search_sounds(use_active_folder).
            parse(admin(Method::PUT, "/workspace", json!({"library_id":"default","folder":lib_dir,"auto_stage":true})).await).await;
            let ctx = parse(agent(Method::GET, "/context", Value::Null).await).await;
            assert_eq!(ctx["free_export"], true);
            assert_eq!(ctx["source_protection"], "read_only_original_files");
            assert!(ctx["libraries"].as_array().is_some_and(|libs| !libs.is_empty()));

            // Folder name search finds nested subfolders quickly by name.
            let searched_folders = parse(
                server
                    .dispatch(call(Method::GET, "/api/v1/projects/default/catalog/folders?q=foot", Value::Null))
                    .await,
            )
            .await;
            assert!(
                searched_folders
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|row| row["path"].as_str().is_some_and(|p| p.ends_with("Footsteps")) && row["count"] == 1)),
                "expected folder search hit for Footsteps, got {searched_folders}"
            );

            // Browse library folders + search by friendly folder name without full path.
            let browsed = parse(agent(Method::POST, "/browse", json!({})).await).await;
            assert!(browsed["folders"].as_array().is_some());
            let found = parse(agent(Method::POST, "/search", json!({"folder":"Footsteps","query":"boot"})).await).await;
            assert_eq!(found["total"], 1);
            let asset_id = found["files"][0]["id"].as_str().unwrap().to_owned();

            // Organize non-destructively (tags, favorite, UCS, group, tag folder).
            let tagged = parse(agent(Method::POST, "/organize", json!({"action":"add_tags","asset_ids":[asset_id],"tags":["Foley","Game"]})).await).await;
            assert_eq!(tagged["updated"], 1);
            let grouped = parse(agent(Method::POST, "/organize", json!({"action":"add_to_group","asset_ids":[asset_id],"group_name":"Hero Steps","create_if_missing":true})).await).await;
            assert_eq!(grouped["updated"], 1);
            let meta = parse(agent(Method::POST, "/organize", json!({"action":"set_metadata","asset_ids":[asset_id],"ucs":"FEETFoot","title":"Hero Boot"})).await).await;
            assert_eq!(meta["updated"], 1);
            let live_after_org = parse(admin(Method::GET, "/live", Value::Null).await).await;
            assert!(live_after_org["catalog_revision"].as_u64().unwrap() >= 3);

            // Live show_in_soundbot with curated asset_ids hydrates assets for zero-click auto-stage.
            let staged = parse(agent(Method::POST, "/presentation", json!({"asset_ids":[asset_id],"note":"Picked hero footstep","autoplay":true})).await).await;
            assert_eq!(staged["auto_stage"], true);
            let details = parse(admin(Method::GET, &format!("/presentations/{}", staged["presentation_id"].as_str().unwrap()), Value::Null).await).await;
            assert_eq!(details["assets"].as_array().unwrap().len(), 1);
            assert_eq!(details["autoplay"], true);

            // Free direct asset export outside library sources succeeds without touching original file.
            let exported = agent(Method::POST, "/exports", json!({"asset_id":asset_id,"output_dir":free_export_dir,"name":"hero_step"})).await;
            assert_eq!(exported.status(), StatusCode::ACCEPTED);
            let export_job: Value = serde_json::from_slice(&exported.into_body().collect().await.unwrap().to_bytes()).unwrap();
            let export_path = format!("/jobs/{}", export_job["job_id"].as_str().unwrap());
            let export_done = loop {
                let next = parse(agent(Method::GET, &export_path, Value::Null).await).await;
                if !matches!(next["state"].as_str(), Some("pending" | "running")) { break next; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            assert_eq!(export_done["state"], "completed", "{export_done}");
            assert!(free_export_dir.join("hero_step.wav").is_file());

            // IRON RULE: exporting into a registered library source directory MUST be rejected!
            let blocked = agent(Method::POST, "/exports", json!({"asset_id":asset_id,"output_dir":lib_dir.join("new"),"name":"overwrite_attempt"})).await;
            assert_eq!(blocked.status(), StatusCode::ACCEPTED);
            let blocked_job: Value = serde_json::from_slice(&blocked.into_body().collect().await.unwrap().to_bytes()).unwrap();
            let blocked_path = format!("/jobs/{}", blocked_job["job_id"].as_str().unwrap());
            let blocked_done = loop {
                let next = parse(agent(Method::GET, &blocked_path, Value::Null).await).await;
                if !matches!(next["state"].as_str(), Some("pending" | "running")) { break next; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            assert_eq!(blocked_done["state"], "failed", "{blocked_done}");
            assert_eq!(blocked_done["error"]["code"], "source_protected");
            assert!(!lib_dir.join("new").exists());
            assert_eq!(fs::read(&input).unwrap(), original);
        });
    }

    #[test]
    #[ignore = "requires native FFmpeg and generated compressed-audio fixtures"]
    fn native_compressed_desktop_media_contract() {
        let sandbox = Fixture::new();
        let directory = PathBuf::from(std::env::var_os("SOUNDBOT_NATIVE_MEDIA_FIXTURES").unwrap());
        let library = Library::open(&sandbox.0.join("profile")).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let server = Server::new_native(library, "fixture".to_owned()).unwrap();
            let root = "/api/v1/projects/default";
            let import = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        &format!("{root}/imports"),
                        json!({"folder_path":directory}),
                    ))
                    .await,
            )
            .await;
            let status = complete(&server, import["job_id"].as_str().unwrap()).await;
            assert_eq!(status["stage"], "done", "{status}");
            let page = parse(
                server
                    .dispatch(call(Method::GET, &format!("{root}/catalog"), Value::Null))
                    .await,
            )
            .await;
            let mut generated = 0;
            for item in page["files"].as_array().unwrap() {
                let asset = item["id"].as_str().unwrap();
                let endpoint = |mode| format!("/api/v1/files/{asset}/{mode}?project_id=default");
                let path = Path::new(item["path"].as_str().unwrap());
                let expected = crate::audio::native_probe(path).unwrap();
                let details = parse(
                    server
                        .dispatch(call(Method::GET, &endpoint("details"), Value::Null))
                        .await,
                )
                .await;
                assert_eq!(details["audio"]["sample_rate"], expected["sample_rate"]);
                let artwork = server
                    .dispatch(call(Method::GET, &endpoint("artwork"), Value::Null))
                    .await;
                if path
                    .file_name()
                    .is_some_and(|name| name == "native-artwork.wav")
                {
                    assert_eq!(details["audio"]["bit_depth"], 16);
                    assert_eq!(details["audio"]["bit_rate"], 768000);
                    assert_eq!(details["tags"]["embedded"]["artist"], "Field Unit");
                    assert_eq!(details["tags"]["embedded"]["MICROPHONE"], "Stereo pair");
                    assert_eq!(details["ixml"]["TAKE"], "2");
                    assert_eq!(details["bwf"]["originator"], "Stage Crew");
                    assert_eq!(details["markers"], json!([{"id":7,"sample":24000}]));
                    assert_eq!(artwork.status(), StatusCode::OK);
                    let info: Value = serde_json::from_str(
                        artwork.headers()["x-soundbot-artwork"].to_str().unwrap(),
                    )
                    .unwrap();
                    assert_eq!(info["role"], 3);
                    assert_eq!(info["description"], "Front artwork");
                    assert_eq!(info["width"], 1250);
                    assert_eq!(info["height"], 900);
                    let png = artwork.into_body().collect().await.unwrap().to_bytes();
                    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
                    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 256);
                } else {
                    assert_eq!(artwork.status(), StatusCode::NO_CONTENT);
                }
                let playback = parse(
                    server
                        .dispatch(call(Method::GET, &endpoint("playback-source"), Value::Null))
                        .await,
                )
                .await;
                if crate::import::requires_playback_transcode(path) {
                    assert_eq!(playback["mode"], "transcoded_wav");
                    let cached = Path::new(playback["path"].as_str().unwrap());
                    let audio = crate::audio::native_probe(cached).unwrap();
                    assert_eq!(audio["sample_rate"], expected["sample_rate"]);
                    assert_eq!(audio["channels"], expected["channels"]);
                    assert!(
                        (audio["duration"].as_f64().unwrap()
                            - expected["duration"].as_f64().unwrap())
                        .abs()
                            < 0.2
                    );
                    let repeated = parse(
                        server
                            .dispatch(call(Method::GET, &endpoint("playback-source"), Value::Null))
                            .await,
                    )
                    .await;
                    assert_eq!(repeated, playback);
                    generated += 1;
                } else {
                    assert_eq!(playback["mode"], "original");
                    assert_eq!(playback["path"], item["path"]);
                }
                let response = server
                    .dispatch(call(Method::HEAD, &endpoint("source"), Value::Null))
                    .await;
                assert_eq!(response.status(), StatusCode::OK);
                assert_eq!(
                    response.headers()["content-type"],
                    crate::import::mime_type(path).unwrap()
                );
                let waveform = parse(
                    server
                        .dispatch(call(Method::GET, &endpoint("waveform"), Value::Null))
                        .await,
                )
                .await;
                assert_eq!(waveform["peaks"].as_array().unwrap().len(), 2000);
            }
            assert_eq!(generated, 5);
        });
    }

    #[test]
    fn native_catalog_relocation_and_folder_exclusion() {
        let sandbox = Fixture::new();
        let original = sandbox.0.join("音效源");
        let shared = original.join("Shared % 測試");
        fs::create_dir_all(&shared).unwrap();
        tone(&shared.join("shared.wav"));
        tone(&original.join("impact.wav"));
        let moved = sandbox.0.join("Moved");
        let loose = sandbox.0.join("loose.wav");
        let library = Library::open(&sandbox.0.join("profile")).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let server = Server::new_native(library, "fixture".to_owned()).unwrap();
            let root = "/api/v1/projects/default";
            let request = |method, suffix, body| {
                let request = call(method, &format!("{root}{suffix}"), body);
                server.dispatch(request)
            };
            let imports = |path: &Path| json!({"folder_path":path});
            let parent = parse(request(Method::POST, "/imports", imports(&original)).await).await;
            let parent = complete(&server, parent["job_id"].as_str().unwrap()).await;
            let child = parse(request(Method::POST, "/imports", imports(&shared)).await).await;
            let child = complete(&server, child["job_id"].as_str().unwrap()).await;
            let removal = json!({"path":shared,"remove_import":true});
            let blocked =
                parse(request(Method::POST, "/catalog/dismiss-folder", removal.clone()).await)
                    .await;
            assert_eq!(blocked, json!({"shared":true,"removed":0}));
            let detach = format!("/sources/{}", child["source_id"].as_str().unwrap());
            assert_eq!(
                parse(request(Method::DELETE, &detach, Value::Null).await).await,
                json!({"removed":0})
            );
            let removed =
                parse(request(Method::POST, "/catalog/dismiss-folder", removal).await).await;
            assert_eq!(removed, json!({"shared":false,"removed":1}));
            assert!(shared.join("shared.wav").is_file());

            let result = parse(request(Method::GET, "/catalog", Value::Null).await).await;
            assert_eq!(result["total"], 1);
            let asset = result["files"][0]["id"].as_str().unwrap();
            let edit = json!({"ids":[asset],"action":"metadata","value":{
                "title":"Edited impact","description":"Room"}});
            assert_eq!(
                parse(request(Method::POST, "/catalog/update", edit).await).await,
                json!({"updated":1})
            );
            fs::rename(&original, &moved).unwrap();
            let relocation = json!({"source_id":parent["source_id"],"destination":moved});
            let relocated =
                parse(request(Method::POST, "/catalog/relocate", relocation).await).await;
            assert_eq!(relocated["updated"], 1);
            let recheck = complete(&server, relocated["job_id"].as_str().unwrap()).await;
            assert_eq!(recheck["stage"], "done");
            let result = parse(request(Method::GET, "/catalog", Value::Null).await).await;
            assert_eq!(result["total"], 1, "excluded subtree returned after moving");
            assert_eq!(result["files"][0]["id"], asset);
            assert_eq!(result["files"][0]["title"], "Edited impact");

            let existing = sandbox.0.join("existing.wav");
            tone(&existing);
            let created =
                parse(request(Method::POST, "/imports", json!({"file_paths":[existing]})).await)
                    .await;
            complete(&server, created["job_id"].as_str().unwrap()).await;
            let conflict = request(
                Method::POST,
                "/catalog/relocate",
                json!({"file_id":asset,"destination":existing}),
            )
            .await;
            assert_eq!(conflict.status(), StatusCode::CONFLICT);
            fs::rename(moved.join("impact.wav"), &loose).unwrap();
            let moved_asset = request(
                Method::POST,
                "/catalog/relocate",
                json!({"file_id":asset,"destination":loose}),
            )
            .await;
            assert_eq!(parse(moved_asset).await, json!({"updated":1}));
            let item = format!("/catalog/items/{asset}");
            let result = parse(request(Method::GET, &item, Value::Null).await).await;
            assert_eq!(result["id"], asset);
            assert_eq!(result["title"], "Edited impact");
            assert_eq!(result["filename"], "loose.wav");
            assert_eq!(result["missing"], false);
            assert!(loose.is_file());
        });
    }

    #[test]
    fn native_import_search_preview_and_export() {
        let sandbox = Fixture::new();
        let source = sandbox.0.join("音效");
        fs::create_dir(&source).unwrap();
        let file = source.join("MetalImpact Straße.WAV");
        tone(&file);
        let output = sandbox.0.join("Export");
        fs::create_dir(&output).unwrap();
        let data = sandbox.0.join("profile");
        let library = Library::open(&data).unwrap();
        assert!(Library::open(&data).is_err());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let server = Server::new_native(library.clone(), "fixture".to_owned()).unwrap();
            let uri = "/api/v1/projects/default/imports";
            let denied = server
                .dispatch(
                    Request::builder()
                        .method(Method::POST)
                        .uri(uri)
                        .body(Full::new(Bytes::new()))
                        .unwrap(),
                )
                .await;
            assert_eq!(denied.status(), StatusCode::FORBIDDEN);
            let imported = parse(
                server
                    .dispatch(call(Method::POST, uri, json!({"folder_path":source})))
                    .await,
            )
            .await;
            let complete_status = complete(&server, imported["job_id"].as_str().unwrap()).await;
            assert_eq!(complete_status["state"], "completed", "{complete_status}");
            assert_eq!(complete_status["imported"], 1);
            let found = parse(
                server
                    .dispatch(call(
                        Method::GET,
                        "/api/v1/projects/default/catalog?q=strasse&filename_category=impacts",
                        Value::Null,
                    ))
                    .await,
            )
            .await;
            let asset = found["files"][0]["id"].as_str().unwrap();
            let clip = json!({"file_id":asset,"duration":0.01});
            let preview = server
                .dispatch(call(
                    Method::POST,
                    "/api/v1/preview",
                    json!({
                        "project_id":"default","rate":48000,"channels":1,"tracks":[{"clips":[clip]}]
                    }),
                ))
                .await;
            assert_eq!(preview.status(), StatusCode::OK);
            let bytes = preview.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(&bytes[..4], b"RIFF");
            let expected: Vec<i16> = hound::WavReader::open(&file)
                .unwrap()
                .samples()
                .map(Result::unwrap)
                .collect();
            let received: Vec<i16> = hound::WavReader::new(bytes.as_ref())
                .unwrap()
                .samples()
                .map(Result::unwrap)
                .collect();
            assert_eq!(received, expected);
            let export = json!({"project_id":"default","clip":clip,"rate":48000,"channels":1,
                "bits":16,"directory":output,"name":"impact"});
            for label in ["impact.wav", "impact (1).wav"] {
                let published = parse(
                    server
                        .dispatch(call(Method::POST, "/api/v1/delivery", export.clone()))
                        .await,
                )
                .await;
                assert_eq!(published["name"], label, "{published}");
                assert_eq!(fs::read(output.join(label)).unwrap(), bytes);
            }
            let rescan = parse(
                server
                    .dispatch(call(Method::POST, uri, json!({"file_paths":[file]})))
                    .await,
            )
            .await;
            let rescanned = complete(&server, rescan["job_id"].as_str().unwrap()).await;
            assert_eq!(rescanned["unchanged"], 1);
            let page = parse(
                server
                    .dispatch(call(
                        Method::GET,
                        "/api/v1/projects/default/catalog?q=strasse",
                        Value::Null,
                    ))
                    .await,
            )
            .await;
            assert_eq!(page["files"][0]["id"], asset);
            let updated = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/projects/default/catalog/update",
                        json!({"ids":[asset],"action":"metadata","value":{
                            "title":"User label", "description":"custom", "tags":["one","one"]
                        }}),
                    ))
                    .await,
            )
            .await;
            assert_eq!(updated["updated"], 1);
            for path in ["catalog/refresh-metadata", "index/rebuild"] {
                let start = parse(
                    server
                        .dispatch(call(
                            Method::POST,
                            &format!("/api/v1/projects/default/{path}"),
                            Value::Null,
                        ))
                        .await,
                )
                .await;
                let status = complete(&server, start["job_id"].as_str().unwrap()).await;
                assert_eq!(status["stage"], "done", "{status}");
            }
            let refreshed = parse(
                server
                    .dispatch(call(
                        Method::GET,
                        "/api/v1/projects/default/catalog?q=label",
                        Value::Null,
                    ))
                    .await,
            )
            .await;
            assert_eq!(refreshed["files"][0]["id"], asset);
            assert_eq!(refreshed["files"][0]["title"], "User label");
            assert_eq!(refreshed["files"][0]["tags"], json!(["one"]));
        });
    }

    #[test]
    fn migration_keeps_v8_backup_and_pending_import_checkpoint() {
        let sandbox = Fixture::new();
        let data = sandbox.0.join("profile");
        let asset = sandbox.0.join("loop.wav");
        tone(&asset);
        let library = Library::open(&data).unwrap();
        let import = library
            .create_import(
                "default",
                crate::library::ImportRequest {
                    folder_path: None,
                    file_paths: Some(vec![asset.to_str().unwrap().to_owned()]),
                    recursive: true,
                },
            )
            .unwrap();
        let job = import["job_id"].as_str().unwrap();
        let path = library.database().to_owned();
        let db = Connection::open_writer(&path).unwrap();
        db.query("UPDATE jobs SET state='running' WHERE id=?", &[Text(job)])
            .unwrap();
        db.exec("DROP TABLE automation_artifacts; DROP TABLE automation_jobs; DROP TABLE automation_candidates;
            DROP TABLE automation_workflows; DROP TABLE automation_directories; DROP TABLE automation_clients;
            DROP TABLE automation_settings; UPDATE schema_meta SET value='8' WHERE key='schema_version';").unwrap();
        drop(db);
        drop(library);
        let upgraded = Library::open(&data).unwrap();
        let interrupted = upgraded.job(job).unwrap().unwrap();
        assert_eq!(interrupted["state"], "failed");
        assert_eq!(interrupted["discovered"], 0);
        let backup =
            Connection::open(&path.with_file_name("soundbot.db.pre-v8-to-v9.bak")).unwrap();
        assert_eq!(
            backup
                .query(
                    "SELECT value FROM schema_meta WHERE key='schema_version'",
                    &[]
                )
                .unwrap(),
            ["8"]
        );
        assert_eq!(
            backup
                .query("SELECT state FROM jobs WHERE id=?", &[Text(job)])
                .unwrap(),
            ["running"]
        );
        assert!(upgraded.resume(job).unwrap());
        upgraded.run_import(job).unwrap();
        let finished = upgraded.job(job).unwrap().unwrap();
        assert_eq!(finished["state"], "completed", "{finished}");
        assert_eq!(finished["imported"], 1);
        let page = Catalog::live(&path, Default::default())
            .find("default", &crate::catalog::Search::default())
            .unwrap();
        assert_eq!(page["files"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn native_catalog_cursor_array_waveform_sqlite_cache_and_concurrency() {
        let sandbox = Fixture::new();
        let data = sandbox.0.join("profile");
        let audio = sandbox.0.join("audio");
        fs::create_dir_all(&audio).unwrap();
        for name in ["alpha.wav", "beta.wav", "gamma.wav"] {
            tone(&audio.join(name));
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let asset_id = runtime.block_on(async {
            let library = Library::open(&data).unwrap();
            let server = Server::new_native(library, "fixture".to_owned()).unwrap();
            let imported = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/projects/default/imports",
                        json!({"folder_path": audio}),
                    ))
                    .await,
            )
            .await;
            let job = complete(&server, imported["job_id"].as_str().unwrap()).await;
            assert_eq!(job["state"], "completed", "{job}");

            // Pagination cursor must be a JSON array matching frontend JSON.stringify(cursor).
            let first = parse(
                server
                    .dispatch(call(
                        Method::GET,
                        "/api/v1/projects/default/catalog?sort=name&limit=1",
                        Value::Null,
                    ))
                    .await,
            )
            .await;
            assert!(first["next_cursor"].is_array(), "{first}");
            let cursor_param: String = url::form_urlencoded::byte_serialize(
                serde_json::to_string(&first["next_cursor"])
                    .unwrap()
                    .as_bytes(),
            )
            .collect();
            let second = parse(
                server
                    .dispatch(call(
                        Method::GET,
                        &format!("/api/v1/projects/default/catalog?sort=name&limit=1&cursor={cursor_param}"),
                        Value::Null,
                    ))
                    .await,
            )
            .await;
            assert_eq!(second["files"].as_array().unwrap().len(), 1);
            assert_ne!(second["files"][0]["id"], first["files"][0]["id"]);
            assert!(second["next_cursor"].is_array());

            let asset_id = first["files"][0]["id"].as_str().unwrap().to_owned();

            // Before first decode, cached_only reports waveform_not_cached.
            let uncached = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/waveforms/batch",
                        json!({"project_id":"default","file_ids":[asset_id],"points":256,"cached_only":true}),
                    ))
                    .await,
            )
            .await;
            assert_eq!(uncached["items"][0]["ok"], false);
            assert_eq!(uncached["items"][0]["error"]["code"], "waveform_not_cached");

            // First decode computes peaks and persists them to SQLite.
            let decoded = parse(
                server
                    .dispatch(call(
                        Method::GET,
                        &format!("/api/v1/files/{asset_id}/waveform?project_id=default"),
                        Value::Null,
                    ))
                    .await,
            )
            .await;
            assert_eq!(decoded["peaks"].as_array().unwrap().len(), 2000);
            assert_eq!(decoded["cached"], false);

            // Burst of 12 concurrent catalog + facet + waveform requests must not return 503 busy.
            let server = std::sync::Arc::new(server);
            let mut handles = Vec::new();
            for index in 0..12 {
                let server = std::sync::Arc::clone(&server);
                let uri = match index % 3 {
                    0 => "/api/v1/projects/default/catalog?limit=10".to_owned(),
                    1 => "/api/v1/projects/default/catalog/facets".to_owned(),
                    _ => format!("/api/v1/files/{asset_id}/waveform?project_id=default"),
                };
                handles.push(tokio::spawn(async move {
                    server
                        .dispatch(call(Method::GET, &uri, Value::Null))
                        .await
                        .status()
                }));
            }
            for handle in handles {
                assert_eq!(handle.await.unwrap(), StatusCode::OK);
            }
            asset_id
        });
        // Wait for blocking workers to release their profile handles before opening the next backend.
        drop(runtime);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            // A new backend with an empty in-memory LRU must read cached peaks from SQLite.
            let restarted_library = Library::open(&data).unwrap();
            let restarted = Server::new_native(restarted_library, "fixture".to_owned()).unwrap();
            let persisted = parse(
                restarted
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/waveforms/batch",
                        json!({"project_id":"default","file_ids":[asset_id],"points":256,"cached_only":true}),
                    ))
                    .await,
            )
            .await;
            assert_eq!(persisted["items"][0]["ok"], true, "{persisted}");
            assert_eq!(persisted["items"][0]["cached"], true);
            assert_eq!(persisted["items"][0]["peaks"].as_array().unwrap().len(), 256);
        });
    }

    #[test]
    fn native_audiomesh_refresh_updates_write_retries_stale_and_parses_401_revoked() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let sandbox = Fixture::new();
        let library = Library::open(&sandbox.0.join("profile")).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stage = Arc::new(AtomicUsize::new(0));
        let stale_once = Arc::new(AtomicUsize::new(0));
        let token = "b".repeat(64);
        let session_id = "11111111-1111-4111-8111-111111111111";
        let project_id = "22222222-2222-4222-8222-222222222222";
        let unit_id = "33333333-3333-4333-8333-333333333333";

        let server_stage = Arc::clone(&stage);
        let server_stale = Arc::clone(&stale_once);
        let mock = std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let mut raw = Vec::new();
                let mut buf = [0_u8; 4096];
                let header_end = loop {
                    let Ok(n) = stream.read(&mut buf) else {
                        break None;
                    };
                    if n == 0 {
                        break None;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        break Some(pos + 4);
                    }
                };
                let Some(header_end) = header_end else {
                    continue;
                };
                let header_text = String::from_utf8_lossy(&raw[..header_end]);
                let content_length = header_text
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while raw.len() < header_end + content_length {
                    let Ok(n) = stream.read(&mut buf) else { break };
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                }
                let body: Value =
                    serde_json::from_slice(&raw[header_end..header_end + content_length]).unwrap();
                let id = body["id"].clone();
                let method = body["method"].as_str().unwrap_or("");
                let current_stage = server_stage.load(Ordering::SeqCst);
                let (status, reply) = if current_stage == 2 {
                    (
                        "401 Unauthorized",
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32001,"data":{"code":"AAPI_ACCESS_REVOKED"}}}),
                    )
                } else {
                    match method {
                        "api.discover" => (
                            "200 OK",
                            json!({"jsonrpc":"2.0","id":id,"result":{"version":1,"mediaRead":"/aapi/v1/media/read","write":current_stage >= 1}}),
                        ),
                        "project.get" => {
                            let rev = if current_stage == 0 {
                                1
                            } else if server_stale.load(Ordering::SeqCst) == 0 {
                                2
                            } else {
                                3
                            };
                            (
                                "200 OK",
                                json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":session_id,"projectId":project_id,"name":"MockStudio","revision":rev}}),
                            )
                        }
                        "object.list" => {
                            if current_stage == 1
                                && server_stale.fetch_add(1, Ordering::SeqCst) == 0
                            {
                                (
                                    "200 OK",
                                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"data":{"code":"STALE_REVISION"}}}),
                                )
                            } else {
                                let rev = if current_stage == 0 { 1 } else { 3 };
                                let items = if body["params"]["kind"] == "workUnits" {
                                    json!([{"uuid":unit_id,"name":"Foley","object":{"objects":[]}}])
                                } else {
                                    json!([])
                                };
                                (
                                    "200 OK",
                                    json!({"jsonrpc":"2.0","id":id,"result":{"revision":rev,"items":items,"nextCursor":null}}),
                                )
                            }
                        }
                        _ => (
                            "200 OK",
                            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"UNKNOWN"}}),
                        ),
                    }
                };
                let payload = reply.to_string();
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
                if current_stage == 2 {
                    break;
                }
            }
        });

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let server = Server::new_native(library, "fixture".to_owned()).unwrap();
            let connected = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/middleware/connect",
                        json!({"host":"audiomesh","url":format!("http://127.0.0.1:{port}/aapi/v1"),"access_token":token}),
                    ))
                    .await,
            )
            .await;
            assert_eq!(connected["write"], false);

            // Grant write permission in Studio and trigger STALE_REVISION once on refresh.
            stage.store(1, Ordering::SeqCst);
            let refreshed = parse(
                server
                    .dispatch(call(Method::POST, "/api/v1/middleware/refresh", json!({})))
                    .await,
            )
            .await;
            assert_eq!(refreshed["write"], true, "{refreshed}");
            assert!(stale_once.load(Ordering::SeqCst) >= 2);

            // Return HTTP 401 with AAPI_ACCESS_REVOKED: must preserve exact error code & clear session.
            stage.store(2, Ordering::SeqCst);
            let revoked = server
                .dispatch(call(Method::POST, "/api/v1/middleware/refresh", json!({})))
                .await;
            assert_eq!(revoked.status(), StatusCode::UNPROCESSABLE_ENTITY);
            let body: Value = serde_json::from_slice(
                &revoked.into_body().collect().await.unwrap().to_bytes(),
            )
            .unwrap();
            assert_eq!(body["code"], "AAPI_ACCESS_REVOKED", "{body}");

            // Active session should now be cleared (subsequent refresh fails immediately without calling Studio).
            let after = server
                .dispatch(call(Method::POST, "/api/v1/middleware/refresh", json!({})))
                .await;
            let after_body: Value = serde_json::from_slice(
                &after.into_body().collect().await.unwrap().to_bytes(),
            )
            .unwrap();
            assert_eq!(after_body["code"], "SESSION_REVOKED", "{after_body}");
        });
        let _ = mock.join();
    }

    #[test]
    fn native_wwise_backup_restore_keeps_active_middleware_session() {
        use sha2::{Digest, Sha256};

        let sandbox = Fixture::new();
        let data = sandbox.0.join("profile");
        let wwise_wav = sandbox.0.join("wwise-original.wav");
        tone(&wwise_wav);
        let before_bytes = fs::read(&wwise_wav).unwrap();
        let before_hash = format!("{:x}", Sha256::digest(&before_bytes));

        let backup_dir = data.join("wwise-backups");
        fs::create_dir_all(&backup_dir).unwrap();
        let backup_id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let backup_path = backup_dir.join(format!("{backup_id}.wav"));
        fs::write(&backup_path, &before_bytes).unwrap();

        // Simulate a modified Wwise WAV on disk after a previous writeback.
        let mut after_bytes = before_bytes.clone();
        if let Some(last) = after_bytes.last_mut() {
            *last ^= 0xff;
        }
        let after_hash = format!("{:x}", Sha256::digest(&after_bytes));
        fs::write(&wwise_wav, &after_bytes).unwrap();

        // Also create a separate FMOD folder host session to prove restore does not tear down active middleware.
        let fmod_dir = sandbox.0.join("fmod-project");
        let fmod_assets = fmod_dir.join("Assets");
        fs::create_dir_all(&fmod_assets).unwrap();
        let fmod_proj = fmod_dir.join("Demo.fspro");
        fs::write(&fmod_proj, b"fmod").unwrap();
        tone(&fmod_assets.join("clip.wav"));

        let library = Library::open(&data).unwrap();
        let db = Connection::open_writer(library.database()).unwrap();
        db.exec("CREATE TABLE IF NOT EXISTS wwise_backups(id TEXT PRIMARY KEY,target TEXT NOT NULL,backup TEXT NOT NULL,before_hash TEXT NOT NULL,after_hash TEXT NOT NULL,created_at TEXT DEFAULT CURRENT_TIMESTAMP)").unwrap();
        db.query(
            "INSERT INTO wwise_backups(id,target,backup,before_hash,after_hash) VALUES(?,?,?,?,?)",
            &[
                Text(backup_id),
                Text(&crate::library::display_path(&wwise_wav).unwrap()),
                Text(&crate::library::display_path(&backup_path).unwrap()),
                Text(&before_hash),
                Text(&after_hash),
            ],
        )
        .unwrap();
        drop(db);

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let server = Server::new_native(library, "fixture".to_owned()).unwrap();
            let opened = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/middleware/connect",
                        json!({"host":"fmod","project_path":fmod_proj,"source_directory":fmod_assets}),
                    ))
                    .await,
            )
            .await;
            let source_id = opened["sources"][0]["id"].as_str().unwrap();

            let restored = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        &format!("/api/v1/middleware/backups/{backup_id}/restore"),
                        Value::Null,
                    ))
                    .await,
            )
            .await;
            assert_eq!(restored["restored"], true);
            assert_eq!(fs::read(&wwise_wav).unwrap(), before_bytes);

            // Active middleware session must still be open and selectable!
            let selected = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        &format!("/api/v1/middleware/sources/{source_id}/select"),
                        json!({}),
                    ))
                    .await,
            )
            .await;
            assert!(selected["token"].is_string(), "{selected}");
        });
    }

    #[test]
    fn native_search_endpoint_returns_scored_results() {
        let sandbox = Fixture::new();
        let profile = sandbox.0.join("profile");
        fs::create_dir(&profile).unwrap();
        let file = sandbox.0.join("sword_clang_tone.wav");
        tone(&file);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let library = Library::open(&profile).unwrap();
        runtime.block_on(async {
            let server = Server::new_native(library, "fixture".to_owned()).unwrap();
            let imported = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/projects/default/imports",
                        json!({"file_paths":[file]}),
                    ))
                    .await,
            )
            .await;
            let job = complete(&server, imported["job_id"].as_str().unwrap()).await;
            assert_eq!(job["state"], "completed");

            let search = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/search",
                        json!({"query":"tone","page":1,"page_size":20,"project_id":"default"}),
                    ))
                    .await,
            )
            .await;
            assert_eq!(search["project_id"], "default");
            assert_eq!(search["total"], 1);
            let first = &search["results"][0];
            assert_eq!(first["audio_file"]["filename"], "sword_clang_tone.wav");
            assert!(
                first["metadata"]["keyword_score"]
                    .as_f64()
                    .is_some_and(f64::is_finite)
            );
        });
    }

    #[test]
    fn native_pooled_catalog_pagination_cache_invalidation_and_batch_waveforms() {
        let sandbox = Fixture::new();
        let profile = sandbox.0.join("profile");
        let audio_root = sandbox.0.join("library");
        let dir_a = audio_root.join("alpha");
        let dir_b = audio_root.join("beta");
        fs::create_dir_all(&profile).unwrap();
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();

        // Create 8 WAVs (mix of mono & stereo, differing durations & folders) to exercise parallel probing & all sorts.
        let specs = [
            (dir_a.join("sfx_01_door.wav"), 1u16, 4_800usize, 0.8f32, 0.0f32),
            (dir_a.join("sfx_02_wind.wav"), 2, 9_600, 0.9, 0.2),
            (dir_a.join("sfx_03_hit.wav"), 1, 14_400, 0.7, 0.0),
            (dir_a.join("sfx_04_boom.wav"), 2, 19_200, 0.4, 0.9),
            (dir_b.join("sfx_05_step.wav"), 1, 7_200, 0.6, 0.0),
            (dir_b.join("sfx_06_rain.wav"), 2, 12_000, 0.85, 0.85),
            (dir_b.join("sfx_07_bell.wav"), 1, 16_800, 0.5, 0.0),
            (dir_b.join("sfx_08_click.wav"), 2, 21_600, 0.95, 0.15),
        ];
        for (path, channels, frames, left_amp, right_amp) in &specs {
            let mut writer = hound::WavWriter::create(
                path,
                hound::WavSpec {
                    channels: *channels,
                    sample_rate: 48_000,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                },
            )
            .unwrap();
            for index in 0..*frames {
                let phase = (index as f32 * 0.05).sin();
                writer
                    .write_sample((phase * left_amp * 28_000.0) as i16)
                    .unwrap();
                if *channels == 2 {
                    writer
                        .write_sample((phase * right_amp * 28_000.0) as i16)
                        .unwrap();
                }
            }
            writer.finalize().unwrap();
        }

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let library = Library::open(&profile).unwrap();
        runtime.block_on(async {
            let server = Server::new_native(library.clone(), "fixture".to_owned()).unwrap();
            let imported = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/projects/default/imports",
                        json!({"folder_path": audio_root, "recursive": true}),
                    ))
                    .await,
            )
            .await;
            let job = complete(&server, imported["job_id"].as_str().unwrap()).await;
            assert_eq!(job["state"], "completed");
            assert_eq!(job["imported"], 8);

            // Verify deferred-JSON cursor pagination parity across EVERY sort mode & FTS5 query.
            for query in [
                "sort=newest&limit=3",
                "sort=name&limit=3",
                "sort=name_desc&limit=3",
                "sort=duration&limit=3",
                "sort=duration_desc&limit=3",
                "sort=folder&limit=3",
                "q=sfx&limit=3",
            ] {
                let mut seen = std::collections::HashSet::new();
                let mut cursor: Option<String> = None;
                let mut pages = 0;
                loop {
                    let mut url = format!("/api/v1/projects/default/catalog?{query}");
                    if let Some(ref c) = cursor {
                        url.push_str("&cursor=");
                        url.push_str(&url::form_urlencoded::byte_serialize(c.as_bytes()).collect::<String>());
                    }
                    let page = parse(server.dispatch(call(Method::GET, &url, Value::Null)).await).await;
                    let files = page["files"].as_array().unwrap();
                    if pages == 0 {
                        assert_eq!(page["total"], 8, "unexpected total for {query}: {page}");
                    }
                    for item in files {
                        let id = item["id"].as_str().unwrap().to_owned();
                        assert!(seen.insert(id), "duplicate row across cursor pages for {query}");
                    }
                    pages += 1;
                    assert!(pages <= 4, "pagination failed to terminate for {query}");
                    if page["next_cursor"].is_null() {
                        break;
                    }
                    cursor = Some(page["next_cursor"].to_string());
                }
                assert_eq!(seen.len(), 8, "cursor pagination missed rows for {query}");
            }

            // Verify CatalogCache serves facets/projects/folders AND invalidates immediately on DB write.
            let initial_facets = parse(
                server
                    .dispatch(call(Method::GET, "/api/v1/projects/default/catalog/facets", Value::Null))
                    .await,
            )
            .await;
            assert_eq!(initial_facets["tags"].as_array().unwrap().len(), 0);
            // Second call hits the versioned cache.
            let cached_facets = parse(
                server
                    .dispatch(call(Method::GET, "/api/v1/projects/default/catalog/facets", Value::Null))
                    .await,
            )
            .await;
            assert_eq!(cached_facets, initial_facets);

            let first_page = parse(
                server
                    .dispatch(call(Method::GET, "/api/v1/projects/default/catalog?limit=8", Value::Null))
                    .await,
            )
            .await;
            let all_ids: Vec<String> = first_page["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f["id"].as_str().unwrap().to_owned())
                .collect();
            let first_id = &all_ids[0];
            parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/projects/default/catalog/update",
                        json!({"ids": [first_id], "action": "tags", "value": ["impact"]}),
                    ))
                    .await,
            )
            .await;
            let updated_facets = parse(
                server
                    .dispatch(call(Method::GET, "/api/v1/projects/default/catalog/facets", Value::Null))
                    .await,
            )
            .await;
            assert_eq!(updated_facets["tags"].as_array().unwrap().len(), 1);
            assert_eq!(updated_facets["tags"][0]["name"], "impact");

            // Verify single-query parallel waveform_batch decode, compact DB persistence, and cached_only batch hit.
            let decoded_batch = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/waveforms/batch",
                        json!({"project_id": "default", "points": 256, "cached_only": false, "file_ids": all_ids}),
                    ))
                    .await,
            )
            .await;
            let decoded_items = decoded_batch["items"].as_array().unwrap();
            assert_eq!(decoded_items.len(), 8);
            assert!(decoded_items.iter().all(|item| item["ok"] == true));
            let stereo_item = decoded_items
                .iter()
                .find(|item| item["channels"] == 2)
                .expect("stereo batch waveform");
            assert_eq!(stereo_item["channel_peaks"].as_array().unwrap().len(), 2);

            // Check compact persisted JSON in SQLite (4-decimal rounding keeps 6000-float stereo JSON < 50 KB).
            let db = library.connect().unwrap();
            let raw_sizes = db
                .query(
                    "SELECT length(peaks_json) FROM files WHERE project_id='default' AND channels=2 LIMIT 1",
                    &[],
                )
                .unwrap();
            let stereo_json_len: usize = raw_sizes[0].parse().unwrap();
            assert!(
                stereo_json_len > 1000 && stereo_json_len < 50_000,
                "expected compact stereo peaks_json, got {stereo_json_len} bytes"
            );

            // Subsequent cached_only batch read succeeds for all 8 files in 1 SQL query.
            let cached_batch = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/waveforms/batch",
                        json!({"project_id": "default", "points": 256, "cached_only": true, "file_ids": all_ids}),
                    ))
                    .await,
            )
            .await;
            assert!(
                cached_batch["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|item| item["ok"] == true && item["cached"] == true)
            );
        });
    }

    #[test]
    fn native_folder_search_ancestors_tag_folder_rename_and_curved_fades() {
        let sandbox = Fixture::new();
        let data = sandbox.0.join("data");
        let library_root = sandbox.0.join("AudioLib");
        let deep = library_root.join("SciFi").join("Doors");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&deep).unwrap();
        let a = deep.join("door_a.wav");
        let b = deep.join("door_b.wav");
        // Constant 0.5 amplitude DC-like pulse waves so curved fade amplitudes are cleanly measurable.
        let write_const = |path: &Path| {
            let mut wav = hound::WavWriter::create(
                path,
                hound::WavSpec {
                    channels: 1,
                    sample_rate: 48_000,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                },
            )
            .unwrap();
            for _ in 0..4800 {
                wav.write_sample(16_384_i16).unwrap();
            }
            wav.finalize().unwrap();
        };
        write_const(&a);
        write_const(&b);

        let library = Library::open(&data).unwrap();
        let db_path = library.database().to_path_buf();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let server = Server::new_native(library, "fixture".to_owned()).unwrap();
            let job = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/projects/default/imports",
                        json!({"folder_path": library_root, "recursive": true}),
                    ))
                    .await,
            )
            .await;
            assert_eq!(
                complete(&server, job["job_id"].as_str().unwrap()).await["state"],
                "completed"
            );

            // Folder search returns cached matches with full root-to-target ancestor chain.
            let found = parse(
                server
                    .dispatch(call(
                        Method::GET,
                        "/api/v1/projects/default/catalog/folders?q=doors",
                        Value::Null,
                    ))
                    .await,
            )
            .await;
            let matches = found.as_array().unwrap();
            assert_eq!(matches.len(), 1);
            let ancestors = matches[0]["ancestors"].as_array().unwrap();
            assert_eq!(ancestors.len(), 3, "expected [AudioLib, SciFi, Doors]: {ancestors:?}");
            assert!(ancestors[2].as_str().unwrap().ends_with("/Doors"));

            // Tag folder create, rename, conflict, assignment, and fast facet cache refresh.
            let cat = parse(
                server
                    .dispatch(call(Method::GET, "/api/v1/projects/default/catalog", Value::Null))
                    .await,
            )
            .await;
            let id_a = cat["files"][0]["id"].as_str().unwrap().to_owned();
            parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/projects/default/catalog/update",
                        json!({"ids": [id_a], "action": "tags", "value": ["door"]}),
                    ))
                    .await,
            )
            .await;
            let f1_reply = server
                .dispatch(call(
                    Method::POST,
                    "/api/v1/projects/default/catalog/tag-folders",
                    json!({"name": "Foley"}),
                ))
                .await;
            assert_eq!(f1_reply.status(), StatusCode::CREATED);
            let f1: Value = serde_json::from_slice(
                &f1_reply.into_body().collect().await.unwrap().to_bytes(),
            )
            .unwrap();
            let folder_id = f1["id"].as_str().unwrap();
            let renamed = parse(
                server
                    .dispatch(call(
                        Method::PATCH,
                        &format!("/api/v1/projects/default/catalog/tag-folders/{folder_id}"),
                        json!({"name": "SciFi Foley"}),
                    ))
                    .await,
            )
            .await;
            assert_eq!(renamed["name"], "SciFi Foley");
            let assign_reply = server
                .dispatch(call(
                    Method::PUT,
                    "/api/v1/projects/default/catalog/tag-folder-assignment",
                    json!({"tag": "door", "folder_id": folder_id}),
                ))
                .await;
            assert_eq!(assign_reply.status(), StatusCode::NO_CONTENT);
            let facets = parse(
                server
                    .dispatch(call(Method::GET, "/api/v1/projects/default/catalog/facets", Value::Null))
                    .await,
            )
            .await;
            assert_eq!(facets["tag_folders"][0]["name"], "SciFi Foley");
            assert_eq!(facets["tags"][0]["folder_id"], folder_id);

            let duplicate = server
                .dispatch(call(
                    Method::POST,
                    "/api/v1/projects/default/catalog/tag-folders",
                    json!({"name": "Ambience"}),
                ))
                .await;
            assert_eq!(duplicate.status(), StatusCode::CREATED);
            for (id, expected) in [
                (folder_id, StatusCode::CONFLICT),
                ("missing", StatusCode::NOT_FOUND),
            ] {
                let response = server
                    .dispatch(call(
                        Method::PATCH,
                        &format!("/api/v1/projects/default/catalog/tag-folders/{id}"),
                        json!({"name": "ambience"}),
                    ))
                    .await;
                assert_eq!(response.status(), expected);
            }

            // Curved fade_in_shape renders cleanly and lifts midpoint gain above linear neutral.
            let render_mid = |shape: f64| {
                let server = &server;
                let id_a = id_a.clone();
                async move {
                    let reply = server
                        .dispatch(call(
                            Method::POST,
                            "/api/v1/preview",
                            json!({
                                "project_id": "default",
                                "rate": 48000,
                                "channels": 1,
                                "tracks": [{
                                    "clips": [{
                                        "file_id": id_a,
                                        "start": 0.0,
                                        "offset": 0.0,
                                        "duration": 0.1,
                                        "gain": 0.0,
                                        "fade_in": 0.1,
                                        "fade_in_curve": "linear",
                                        "fade_in_shape": shape
                                    }]
                                }]
                            }),
                        ))
                        .await;
                    assert_eq!(reply.status(), StatusCode::OK);
                    let pcm = reply.into_body().collect().await.unwrap().to_bytes();
                    let mid = 2400 * 4;
                    f32::from_le_bytes(pcm[mid..mid + 4].try_into().unwrap())
                }
            };
            let neutral = render_mid(0.0).await;
            let convex = render_mid(0.75).await;
            let concave = render_mid(-0.75).await;
            assert!(
                convex > neutral + 0.1 && neutral > concave + 0.1,
                "expected convex ({convex}) > neutral ({neutral}) > concave ({concave})"
            );

            // Create, rename, and delete a custom collection; verify facets update immediately
            // and assets remain intact after collection deletion.
            let created_group = parse(
                server
                    .dispatch(call(
                        Method::POST,
                        "/api/v1/projects/default/folders",
                        json!({"name": "Combat"}),
                    ))
                    .await,
            )
            .await;
            let group_id = created_group["folder_id"].as_str().unwrap().to_owned();
            let grouped = server
                .dispatch(call(
                    Method::POST,
                    "/api/v1/projects/default/catalog/update",
                    json!({"ids": [id_a], "action": "group", "value": group_id}),
                ))
                .await;
            assert_eq!(grouped.status(), StatusCode::OK);
            let renamed_group = server
                .dispatch(call(
                    Method::PUT,
                    &format!("/api/v1/projects/default/folders/{group_id}"),
                    json!({"name": "Boss Combat"}),
                ))
                .await;
            assert_eq!(renamed_group.status(), StatusCode::OK);
            let facets_with_group = parse(
                server
                    .dispatch(call(Method::GET, "/api/v1/projects/default/catalog/facets", Value::Null))
                    .await,
            )
            .await;
            assert!(facets_with_group["groups"]
                .as_array()
                .unwrap()
                .iter()
                .any(|g| g["id"] == group_id && g["name"] == "Boss Combat"));

            let deleted_group = server
                .dispatch(call(
                    Method::DELETE,
                    &format!("/api/v1/projects/default/folders/{group_id}"),
                    Value::Null,
                ))
                .await;
            assert_eq!(deleted_group.status(), StatusCode::OK);
            let facets_after_delete = parse(
                server
                    .dispatch(call(Method::GET, "/api/v1/projects/default/catalog/facets", Value::Null))
                    .await,
            )
            .await;
            assert!(facets_after_delete["groups"]
                .as_array()
                .unwrap()
                .iter()
                .all(|g| g["id"] != group_id));
            let missing_delete = server
                .dispatch(call(
                    Method::DELETE,
                    &format!("/api/v1/projects/default/folders/{group_id}"),
                    Value::Null,
                ))
                .await;
            assert_eq!(missing_delete.status(), StatusCode::NOT_FOUND);
            let remaining = parse(
                server
                    .dispatch(call(Method::GET, "/api/v1/projects/default/catalog", Value::Null))
                    .await,
            )
            .await;
            assert!(remaining["files"]
                .as_array()
                .unwrap()
                .iter()
                .any(|file| file["id"] == id_a));

            // Malformed tags JSON on a row must not break /catalog/facets.
            let db_conn = crate::sqlite::Connection::open_writer(&db_path).unwrap();
            db_conn
                .query(
                    "UPDATE files SET tags='not-valid-json' WHERE file_uuid=?",
                    &[crate::sqlite::Parameter::Text(&id_a)],
                )
                .unwrap();
            drop(db_conn);
            let facets_after_corrupt_tags = server
                .dispatch(call(Method::GET, "/api/v1/projects/default/catalog/facets", Value::Null))
                .await;
            assert_eq!(facets_after_corrupt_tags.status(), StatusCode::OK);
        });
    }
}
