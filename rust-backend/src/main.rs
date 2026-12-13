// SPDX-License-Identifier: GPL-3.0-or-later

mod assistant;
mod audio;
mod automation;
mod automation_security;
mod catalog;
mod cleanup;
mod ffmpeg;
mod import;
mod legacy_sha1;
mod library;
mod mcp;
mod middleware;
mod mix;
mod native_api;
mod native_effects;
mod native_media;
mod native_render;
mod preview_warnings;
mod provider_http;
mod reverb;
mod search_text;
mod server;
mod sqlite;
mod ucs;
mod vst;
mod vst_worker;
mod wave;
mod wave_metadata;

use std::env;
use std::io::{self, Write};
use std::path::PathBuf;

use anyhow::{Context, Result};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;
use tokio::net::TcpListener;

use crate::catalog::{Catalog, Search};
use crate::server::Server;

fn main() -> Result<()> {
    let arguments: Vec<_> = env::args_os().skip(1).collect();
    if let Some(mode) = arguments.first().and_then(|mode| mode.to_str()) {
        match mode {
            "--vst3-worker" if arguments.len() == 1 => return vst_worker::run(),
            "--mcp-stdio" if arguments.len() == 3 && arguments[1] == "--client-id" => {
                let id = arguments[2]
                    .to_str()
                    .context("Invalid automation client ID")?;
                return runtime()?.block_on(mcp::run(id, required_path("SOUNDBOT_USER_DATA_DIR")?));
            }
            "--worker-version" if arguments.len() == 1 => {
                println!("soundbot-worker/1");
                return Ok(());
            }
            "--native-version" if arguments.len() == 1 => {
                println!("soundbot-native/1");
                return Ok(());
            }
            "--native-initialize" if arguments.len() == 1 => {
                let _library = library::Library::open(&required_path("SOUNDBOT_USER_DATA_DIR")?)?;
                println!("soundbot-native/1");
                return Ok(());
            }
            "--native-ffmpeg-check" if arguments.len() == 1 => {
                ffmpeg::require_runtime()?;
                println!("ffmpeg/8");
                return Ok(());
            }
            "--native-media-probe" if arguments.len() == 2 => {
                println!(
                    "{}",
                    audio::native_probe(PathBuf::from(&arguments[1]).as_path())?
                );
                return Ok(());
            }
            "--native-media-loudness" if arguments.len() == 2 => {
                let result = ffmpeg::loudness(PathBuf::from(&arguments[1]).as_path())?;
                println!("{}", serde_json::to_string(&result)?);
                return Ok(());
            }
            "--native-service" if arguments.len() == 1 => {
                let token = env::var("SOUNDBOT_IPC_TOKEN").context("Missing desktop token")?;
                let library = library::Library::open(&required_path("SOUNDBOT_USER_DATA_DIR")?)?;
                return runtime()?.block_on(serve(Server::new_native(library, token)?));
            }
            "--worker-pcm" if arguments.len() == 6 => {
                let parse =
                    |index: usize| arguments[index].to_str().context("Invalid PCM argument");
                let mut stdout = io::stdout().lock();
                return audio::stream_pcm(
                    PathBuf::from(&arguments[1]).as_path(),
                    parse(2)?.parse()?,
                    parse(3)?.parse()?,
                    parse(4)?.parse()?,
                    parse(5)?.parse()?,
                    &mut stdout,
                );
            }
            "--worker-catalog" if arguments.len() == 2 => {
                return catalog::worker_search(PathBuf::from(&arguments[1]).as_path());
            }
            "--worker-scan" if arguments.len() == 3 => {
                let recursive = match arguments[2].to_str() {
                    Some("recursive") => true,
                    Some("flat") => false,
                    _ => anyhow::bail!("Invalid import scan mode"),
                };
                return import::scan(
                    &PathBuf::from(&arguments[1]),
                    recursive,
                    &mut io::stdout().lock(),
                );
            }
            "--worker-probe-batch" if arguments.len() == 1 => {
                return import::probe_batch(io::stdin().lock(), &mut io::stdout().lock());
            }
            "--worker-mix" if arguments.len() == 1 => {
                return mix::stream(io::stdin().lock(), &mut io::stdout().lock());
            }
            "--worker-probe" if arguments.len() == 2 => {
                let metadata = audio::probe_pcm(PathBuf::from(&arguments[1]).as_path())?;
                println!("{metadata}");
                return Ok(());
            }
            "--worker-wave-details" if arguments.len() == 2 => {
                let metadata = wave_metadata::details(PathBuf::from(&arguments[1]).as_path())?;
                println!("{metadata}");
                return Ok(());
            }
            "--worker-waveform" if arguments.len() == 3 => {
                let count = arguments[2]
                    .to_str()
                    .context("Invalid waveform bin count")?
                    .parse()?;
                let (peaks, rate, frames) =
                    audio::mono_waveform(PathBuf::from(&arguments[1]).as_path(), count)?;
                // Serialize the same f32 peaks as double precision HTTP JSON.
                let peaks: Vec<_> = peaks.into_iter().map(f64::from).collect();
                println!(
                    "{}",
                    json!({"peaks": peaks, "sample_rate": rate, "frames": frames})
                );
                return Ok(());
            }
            _ => {}
        }
    }
    let snapshot = required_path("SOUNDBOT_RUST_SNAPSHOT")?;
    let audio_root = required_path("SOUNDBOT_RUST_AUDIO_ROOT")?;
    let catalog = Catalog::open(&snapshot, &audio_root)?;
    let arguments: Vec<_> = arguments
        .iter()
        .map(|argument| argument.to_string_lossy())
        .collect();
    match arguments.as_slice() {
        [] => runtime()?.block_on(serve(Server::new(
            catalog,
            env::var("SOUNDBOT_IPC_TOKEN").context("Missing desktop token")?,
        )?)),
        [mode, library, query] if mode == "--check-search" => {
            let result = catalog.find(
                library,
                &Search {
                    q: query.to_string(),
                    ..Search::default()
                },
            )?;
            println!("{result}");
            Ok(())
        }
        [mode, library, asset, start, seconds] if mode == "--check-preview" => {
            let path = catalog
                .wav_path(library, asset)?
                .context("No permitted WAV for this asset")?;
            let wav = audio::preview(&path, start.parse()?, seconds.parse()?)?;
            println!(
                "{}",
                json!({"type":"audio","mimeType":"audio/wav","data":STANDARD.encode(wav)})
            );
            Ok(())
        }
        _ => anyhow::bail!(
            "Expected server mode, --check-search LIBRARY QUERY or --check-preview LIBRARY ASSET START SECONDS"
        ),
    }
}

fn required_path(name: &str) -> Result<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .with_context(|| format!("Set {name}"))
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?)
}

async fn serve(server: Server) -> Result<()> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    let port = listener.local_addr()?.port();
    server.publish_automation(port)?;
    println!("BOUND_PORT={port}");
    io::stdout().flush()?;
    let (parent_closed, shutdown) = tokio::sync::oneshot::channel();
    // The parent owns the writer. EOF works on both desktop platforms and
    // also arrives when Electron terminates unexpectedly.
    std::thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
        let _ = parent_closed.send(());
    });
    server
        .listen(listener, async {
            let _ = shutdown.await;
        })
        .await
}
