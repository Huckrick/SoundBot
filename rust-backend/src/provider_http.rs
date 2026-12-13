// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, ensure};

const LIMIT: u64 = 2 * 1024 * 1024;

fn program() -> Result<PathBuf> {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").context("Missing Windows system directory")?;
        let root = PathBuf::from(root);
        ensure!(root.is_absolute(), "Invalid Windows system directory");
        return Ok(root.join("System32/curl.exe"));
    }
    Ok(PathBuf::from("/usr/bin/curl"))
}

fn option(config: &mut String, name: &str, value: &str) -> Result<()> {
    ensure!(!value.contains(['\0', '\r', '\n']), "Invalid HTTP option");
    config.push_str(name);
    config.push_str(" = \"");
    for character in value.chars() {
        if matches!(character, '"' | '\\') {
            config.push('\\');
        }
        config.push(character);
    }
    config.push_str("\"\n");
    Ok(())
}

pub struct Response {
    pub status: u16,
    pub data: Vec<u8>,
}

struct Terminate(Arc<Mutex<Child>>);

impl Drop for Terminate {
    fn drop(&mut self) {
        if let Ok(mut child) = self.0.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub async fn request(
    url: &url::Url,
    headers: &[(String, String)],
    payload: Option<&str>,
    timeout: Duration,
) -> Result<Response> {
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none(),
        "Invalid HTTP destination"
    );
    let mut flags = String::new();
    option(&mut flags, "url", url.as_str())?;
    for (name, value) in headers {
        let name = hyper::header::HeaderName::from_bytes(name.as_bytes())?;
        hyper::header::HeaderValue::from_str(value)?;
        ensure!(
            !matches!(
                name.as_str(),
                "host"
                    | "content-length"
                    | "transfer-encoding"
                    | "connection"
                    | "proxy-authorization"
            ),
            "Invalid provider header"
        );
        option(&mut flags, "header", &format!("{name}: {value}"))?;
    }
    if let Some(data) = payload {
        // The request is inline JSON. curl must never interpret a body as a filename.
        ensure!(data.starts_with('{'), "Expected a JSON object");
        option(&mut flags, "data-binary", data)?;
    }
    let mut command = Command::new(program()?);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x08000000);
    let mut child = command
        .args([
            "-q",
            "--silent",
            "--globoff",
            "--proto",
            "=https,http",
            "--max-redirs",
            "0",
            "--connect-timeout",
            "5",
            "--max-time",
        ])
        .arg(timeout.as_secs().to_string())
        .args([
            "--max-filesize",
            "2097152",
            "--write-out",
            "\n%{http_code}",
            "--config",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("System HTTP transport unavailable")?;
    let mut input = child.stdin.take().context("Missing HTTP request pipe")?;
    let output = child.stdout.take().context("Missing HTTP reply pipe")?;
    let child = Arc::new(Mutex::new(child));
    let _terminate = Terminate(Arc::clone(&child));
    let mut data = tokio::task::spawn_blocking(move || {
        input.write_all(flags.as_bytes())?;
        drop(input);
        let mut data = Vec::new();
        output.take(LIMIT + 5).read_to_end(&mut data)?;
        let started = std::time::Instant::now();
        while data.len() as u64 <= LIMIT + 4 {
            let status = child
                .lock()
                .map_err(|_| anyhow::anyhow!("HTTP process unavailable"))?
                .try_wait()?;
            if let Some(status) = status {
                ensure!(status.success(), "Provider connection failed");
                break;
            }
            ensure!(
                started.elapsed() < Duration::from_secs(1),
                "HTTP transport did not exit"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok::<_, anyhow::Error>(data)
    })
    .await??;
    ensure!(
        data.len() as u64 <= LIMIT + 4,
        "Provider response exceeds the size limit"
    );
    let status_at = data.len().checked_sub(4).context("Missing HTTP status")?;
    let status = data
        .get(status_at + 1..)
        .and_then(|status| std::str::from_utf8(status).ok())
        .and_then(|status| status.parse().ok())
        .context("Invalid HTTP status")?;
    ensure!(
        data[status_at] == b'\n',
        "Missing HTTP response status marker"
    );
    data.truncate(status_at);
    Ok(Response { status, data })
}
