// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use uuid::Uuid;

const MAX_FRAME: usize = 32 * 1024 * 1024;
const MAX_HEADER: u64 = 4096;

pub(super) struct Client {
    socket: BufReader<TcpStream>,
    request: u64,
}

impl Client {
    pub fn open(address: &str) -> Result<Self> {
        let url = url::Url::parse(address)?;
        let port = url.port().context("Enter a local WAAPI port")?;
        ensure!(
            url.scheme() == "ws"
                && url.path() == "/waapi"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "Enter a local WAAPI URL"
        );
        let candidates: Vec<SocketAddr> = match url.host_str() {
            Some("localhost") => vec![
                SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
                SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
            ],
            Some("127.0.0.1") => vec![SocketAddr::from((Ipv4Addr::LOCALHOST, port))],
            Some("[::1]") => vec![SocketAddr::from((Ipv6Addr::LOCALHOST, port))],
            _ => bail!("Enter a local WAAPI URL"),
        };
        let mut connected = None;
        for candidate in &candidates {
            if let Ok(stream) = TcpStream::connect_timeout(candidate, Duration::from_secs(3)) {
                connected = Some((*candidate, stream));
                break;
            }
        }
        let (address, mut socket) =
            connected.context("Cannot connect to the local Wwise authoring API")?;
        socket.set_read_timeout(Some(Duration::from_secs(12)))?;
        socket.set_write_timeout(Some(Duration::from_secs(3)))?;
        let key = STANDARD.encode(Uuid::new_v4().as_bytes());
        write!(
            socket,
            "GET /waapi HTTP/1.1\r\nHost: {address}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: wamp.2.json\r\n\r\n"
        )?;
        let mut socket = BufReader::new(socket);
        let block = socket.by_ref().take(MAX_HEADER);
        let mut block = block;
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            let count = block.read_line(&mut line)?;
            ensure!(
                count > 0 && line.ends_with("\r\n"),
                "Invalid WebSocket handshake"
            );
            if line == "\r\n" {
                break;
            }
            lines.push(line.trim_end().to_owned());
        }
        ensure!(
            lines
                .first()
                .and_then(|line| line.split_whitespace().nth(1))
                == Some("101"),
            "Wwise rejected WAAPI upgrade"
        );
        let mut upgrade = false;
        let mut connection = false;
        let mut protocol = false;
        let mut verified = false;
        let expected = accept(&key);
        for line in &lines[1..] {
            let (key, value) = line.split_once(':').context("Invalid WebSocket header")?;
            let value = value.trim();
            match key.to_ascii_lowercase().as_str() {
                "upgrade" => upgrade = value.eq_ignore_ascii_case("websocket"),
                "connection" => {
                    connection = value
                        .split(',')
                        .any(|part| part.trim().eq_ignore_ascii_case("upgrade"))
                }
                "sec-websocket-protocol" => protocol = value == "wamp.2.json",
                "sec-websocket-accept" => verified = value == expected,
                _ => {}
            }
        }
        ensure!(
            upgrade && connection && protocol && verified,
            "Invalid Wwise WebSocket upgrade"
        );
        let mut client = Self { socket, request: 0 };
        client.send(
            1,
            json!([1,"realm1",{"roles":{"caller":{}}}])
                .to_string()
                .as_bytes(),
        )?;
        let welcome = client.receive()?;
        if welcome[0] == 3 {
            let reason = welcome[2].as_str().unwrap_or("aborted");
            bail!("WAAPI 查询失败 ({reason})");
        }
        ensure!(welcome[0] == 2, "Wwise rejected WAMP session");
        Ok(client)
    }

    pub fn call(&mut self, uri: &str, options: Value, args: Value) -> Result<Value> {
        self.request += 1;
        let data = json!([48, self.request, options, uri, [], args]);
        self.send(1, data.to_string().as_bytes())?;
        let deadline = std::time::Instant::now() + Duration::from_secs(12);
        let result = loop {
            ensure!(
                std::time::Instant::now() < deadline,
                "Wwise did not complete its response"
            );
            let message = self.receive()?;
            match message[0].as_u64() {
                Some(50) if message[1] == self.request => break message,
                Some(8) if message[1] == 48 && message[2] == self.request => {
                    let uri = message[4].as_str().unwrap_or("wamp.error");
                    bail!("WAAPI 查询失败 ({uri})");
                }
                Some(3 | 6) => bail!("Wwise closed the session"),
                Some(36) => continue, // Skip unsolicited WAMP EVENT frames.
                _ => bail!("Wwise object query failed"),
            }
        };
        result
            .get(4)
            .or_else(|| result[3].get(0))
            .cloned()
            .context("Missing Wwise result")
    }

    pub fn objects(&mut self, query: &str, fields: &[&str]) -> Result<Vec<Value>> {
        let content = self.call(
            "ak.wwise.core.object.get",
            json!({"return": fields}),
            json!({"waql": query}),
        )?;
        let objects = content["return"]
            .as_array()
            .context("Missing Wwise object list")?;
        ensure!(objects.len() <= 100_000, "Wwise returned too many objects");
        Ok(objects.clone())
    }

    fn send(&mut self, opcode: u8, data: &[u8]) -> Result<()> {
        let socket = self.socket.get_mut();
        let mask: [u8; 4] = Uuid::new_v4().as_bytes()[..4].try_into()?;
        let mut frame = Vec::with_capacity(data.len() + 14);
        frame.push(0x80 | opcode);
        match data.len() {
            0..=125 => frame.push(0x80 | data.len() as u8),
            126..=65535 => {
                frame.push(0x80 | 126);
                frame.extend((data.len() as u16).to_be_bytes());
            }
            _ => {
                frame.push(0x80 | 127);
                frame.extend((data.len() as u64).to_be_bytes());
            }
        }
        frame.extend(mask);
        frame.extend(
            data.iter()
                .enumerate()
                .map(|(index, byte)| byte ^ mask[index % 4]),
        );
        socket.write_all(&frame)?;
        Ok(())
    }

    fn receive(&mut self) -> Result<Value> {
        let mut complete = Vec::new();
        let mut started = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(12);
        loop {
            ensure!(
                std::time::Instant::now() < deadline,
                "Wwise did not complete its response"
            );
            let mut header = [0; 2];
            self.socket.read_exact(&mut header)?;
            ensure!(
                header[0] & 0x70 == 0 && header[1] & 0x80 == 0,
                "Invalid Wwise WebSocket frame"
            );
            let fin = header[0] & 0x80 != 0;
            let opcode = header[0] & 0xf;
            let length = read_length(&mut self.socket, header[1])?;
            if opcode >= 8 {
                ensure!(fin && length <= 125, "Invalid WebSocket control frame");
                let mut control = [0; 125];
                self.socket.read_exact(&mut control[..length])?;
                match opcode {
                    8 => bail!("Wwise closed the session"),
                    9 => self.send(10, &control[..length])?,
                    10 => {}
                    _ => bail!("Unsupported WebSocket control frame"),
                }
                continue;
            }
            ensure!(
                (!started && opcode == 1) || (started && opcode == 0),
                "Unexpected Wwise WebSocket frame"
            );
            ensure!(
                length <= MAX_FRAME - complete.len(),
                "Wwise response exceeds the size limit"
            );
            let index = complete.len();
            complete.resize(index + length, 0);
            self.socket.read_exact(&mut complete[index..])?;
            if fin {
                return Ok(serde_json::from_slice(&complete)?);
            }
            started = true;
        }
    }
}

fn read_length(socket: &mut impl Read, length: u8) -> Result<usize> {
    let length = match length {
        0..=125 => u64::from(length),
        126 => {
            let mut raw = [0; 2];
            socket.read_exact(&mut raw)?;
            u64::from(u16::from_be_bytes(raw))
        }
        127 => {
            let mut raw = [0; 8];
            socket.read_exact(&mut raw)?;
            u64::from_be_bytes(raw)
        }
        _ => bail!("Invalid WebSocket length"),
    };
    ensure!(
        length <= MAX_FRAME as u64,
        "Wwise response exceeds the size limit"
    );
    Ok(length as usize)
}

// RFC 6455 fixes SHA-1 for the non-secret upgrade challenge. Only the short
// key and fixed WebSocket GUID are hashed.
fn accept(key: &str) -> String {
    let mut input = key.as_bytes().to_vec();
    input.extend(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    STANDARD.encode(crate::legacy_sha1::digest(input))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn write_server_frame(stream: &mut TcpStream, text: &str) {
        let data = text.as_bytes();
        let mut frame = vec![0x81];
        if data.len() <= 125 {
            frame.push(data.len() as u8);
        } else {
            frame.push(126);
            frame.extend((data.len() as u16).to_be_bytes());
        }
        frame.extend_from_slice(data);
        stream.write_all(&frame).unwrap();
    }

    fn read_client_frame(stream: &mut TcpStream) -> Value {
        let mut header = [0_u8; 2];
        stream.read_exact(&mut header).unwrap();
        let len = match header[1] & 0x7f {
            n @ 0..=125 => n as usize,
            126 => {
                let mut raw = [0_u8; 2];
                stream.read_exact(&mut raw).unwrap();
                u16::from_be_bytes(raw) as usize
            }
            _ => panic!("unexpected length"),
        };
        let mut mask = [0_u8; 4];
        stream.read_exact(&mut mask).unwrap();
        let mut payload = vec![0_u8; len];
        stream.read_exact(&mut payload).unwrap();
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[i % 4];
        }
        serde_json::from_slice(&payload).unwrap()
    }

    #[test]
    fn websocket_upgrade_matches_rfc_fixture() {
        assert_eq!(
            accept("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn waapi_skips_events_and_surfaces_wamp_errors() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut req = Vec::new();
            let mut b = [0_u8; 1];
            while !req.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut b).unwrap();
                req.push(b[0]);
            }
            let text = String::from_utf8_lossy(&req);
            let key = text
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.eq_ignore_ascii_case("sec-websocket-key")
                        .then(|| v.trim().to_owned())
                })
                .unwrap();
            let reply = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Protocol: wamp.2.json\r\nSec-WebSocket-Accept: {}\r\n\r\n",
                accept(&key)
            );
            stream.write_all(reply.as_bytes()).unwrap();
            let hello = read_client_frame(&mut stream);
            assert_eq!(hello[0], 1);
            write_server_frame(&mut stream, r#"[2, 1, {}]"#);

            let first = read_client_frame(&mut stream);
            assert_eq!(first[0], 48);
            // Send an unsolicited EVENT before the real RESULT.
            write_server_frame(&mut stream, r#"[36, 99, 100, {}]"#);
            write_server_frame(
                &mut stream,
                &format!(
                    r#"[50, {}, {{}}, [], {{"return":[{{"id":"obj-1"}}]}}]"#,
                    first[1]
                ),
            );

            let second = read_client_frame(&mut stream);
            write_server_frame(
                &mut stream,
                &format!(
                    r#"[8, 48, {}, {{}}, "ak.wwise.invalid_arguments"]"#,
                    second[1]
                ),
            );
        });

        let mut client = Client::open(&format!("ws://localhost:{port}/waapi")).unwrap();
        let objects = client.objects("$ from type Project", &["id"]).unwrap();
        assert_eq!(objects, vec![json!({"id": "obj-1"})]);
        let error = client
            .objects("$ invalid", &["id"])
            .unwrap_err()
            .to_string();
        assert_eq!(error, "WAAPI 查询失败 (ak.wwise.invalid_arguments)");
        server.join().unwrap();
    }
}
