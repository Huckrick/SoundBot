// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const LIMIT: u64 = 65_536;
pub const PREFIX: &str = "/api/v1/automation";

pub fn id() -> String {
    Uuid::new_v4().simple().to_string()
}

pub fn secret() -> Result<String> {
    let mut bytes = [0; 32];
    private::random(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub fn valid_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn digest(value: &[u8]) -> String {
    format!("{:x}", Sha256::digest(value))
}

pub fn equal(left: &str, right: &str) -> bool {
    left.len() == right.len()
        && left
            .bytes()
            .zip(right.bytes())
            .fold(0, |delta, (a, b)| delta | (a ^ b))
            == 0
}

pub fn proof(key: &str, challenge: &str) -> Result<String> {
    ensure!(
        valid_hex(key, 64) && valid_hex(challenge, 64),
        "Invalid automation proof parameters"
    );
    let mut inner = [0x36; 64];
    let mut outer = [0x5c; 64];
    for index in 0..32 {
        let byte = u8::from_str_radix(&key[index * 2..index * 2 + 2], 16)?;
        inner[index] ^= byte;
        outer[index] ^= byte;
    }
    let mut hash = Sha256::new();
    hash.update(inner);
    hash.update(challenge.as_bytes());
    let inner_hash = hash.finalize();
    let mut hash = Sha256::new();
    hash.update(outer);
    hash.update(inner_hash);
    Ok(format!("{:x}", hash.finalize()))
}

pub fn credential_path(profile: &Path, client_id: &str) -> Result<PathBuf> {
    ensure!(valid_hex(client_id, 32), "Invalid automation client ID");
    Ok(profile
        .join("automation")
        .join("clients")
        .join(format!("{client_id}.json")))
}

pub fn publish(profile: &Path, port: u16, instance: &str, secret: &str) -> Result<()> {
    write(
        &profile.join("automation/instance.json"),
        &json!({
            "version":1,"instance_id":instance,"pid":std::process::id(),"connection_secret":secret,
            "endpoint":format!("http://127.0.0.1:{port}{PREFIX}")
        }),
    )
}

pub struct Registration {
    pub port: u16,
    pub instance: String,
    pub key: String,
    pub token: String,
}

pub fn discover(profile: &Path, client_id: &str) -> Result<Registration> {
    let root = profile.join("automation");
    let instance = read(&root.join("instance.json"))?;
    let client = read(&credential_path(profile, client_id)?)?;
    let port = instance["endpoint"]
        .as_str()
        .and_then(|url| url.strip_prefix("http://127.0.0.1:"))
        .and_then(|url| url.strip_suffix(PREFIX))
        .filter(|port| port.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|port| port.parse::<u16>().ok())
        .filter(|port| *port > 0)
        .context("Invalid automation endpoint")?;
    ensure!(
        instance["version"] == 1 && client["client_id"] == client_id,
        "Invalid automation registration"
    );
    let field = |data: &Value, field: &str, size| -> Result<String> {
        Ok(data[field]
            .as_str()
            .filter(|value| valid_hex(value, size))
            .context("Invalid automation registration")?
            .to_owned())
    };
    Ok(Registration {
        port,
        instance: field(&instance, "instance_id", 32)?,
        key: field(&instance, "connection_secret", 64)?,
        token: field(&client, "token", 64)?,
    })
}

pub(crate) fn read(path: &Path) -> Result<Value> {
    let file = private::open(path)?;
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= LIMIT,
        "Automation registration is too large"
    );
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn write(path: &Path, value: &Value) -> Result<()> {
    let parent = path.parent().context("Missing automation directory")?;
    private::directory(parent)?;
    let stage = parent.join(format!(".{}.tmp", id()));
    let result = (|| {
        let mut file = private::create(&stage)?;
        serde_json::to_writer(&mut file, value)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&stage, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&stage);
    }
    result
}

#[cfg(unix)]
mod private {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};

    pub fn random(bytes: &mut [u8]) -> Result<()> {
        File::open("/dev/urandom")?.read_exact(bytes)?;
        Ok(())
    }

    pub fn directory(path: &Path) -> Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)?;
        let metadata = path.symlink_metadata()?;
        ensure!(
            metadata.is_dir() && metadata.uid() == unsafe { libc::geteuid() },
            "Invalid automation directory"
        );
        if metadata.mode() & 0o077 != 0 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    pub fn open(path: &Path) -> Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let info = file.metadata()?;
        ensure!(
            info.is_file() && info.uid() == unsafe { libc::geteuid() } && info.mode() & 0o077 == 0,
            "Automation registration must belong to the current user"
        );
        Ok(file)
    }

    pub fn create(path: &Path) -> Result<File> {
        Ok(OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?)
    }
}

#[cfg(windows)]
#[path = "automation_security_windows.rs"]
mod private;
