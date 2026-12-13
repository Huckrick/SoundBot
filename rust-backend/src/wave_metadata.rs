// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use serde_json::{Map, Value, json};

use crate::wave::{Wave, le_u16, le_u32, le_u64};

const MAX_CHUNK: usize = 512 * 1024;
const MAX_FIELDS: usize = 128;
const MAX_TEXT: usize = 8192;

pub(crate) fn embedded_tags(path: &Path) -> Result<BTreeMap<String, String>> {
    let mut wave = Wave::open(path)?;
    let mut tags = BTreeMap::new();
    for chunk in wave.chunks.clone() {
        if chunk.id.eq_ignore_ascii_case(b"id3 ") && chunk.size <= 32 * 1024 * 1024 {
            let bytes = wave.payload(chunk, 32 * 1024 * 1024)?;
            read_id3(&bytes, &mut tags);
        }
    }
    Ok(tags)
}

fn syncsafe(bytes: &[u8]) -> Option<usize> {
    bytes.iter().try_fold(0, |size, byte| {
        (*byte < 128).then_some((size << 7) | usize::from(*byte))
    })
}

fn read_id3(bytes: &[u8], tags: &mut BTreeMap<String, String>) {
    if bytes.len() < 10 || !bytes.starts_with(b"ID3") || !matches!(bytes[3], 3 | 4) {
        return;
    }
    let v4 = bytes[3] == 4;
    let Some(length) = syncsafe(&bytes[6..10]) else {
        return;
    };
    let Some(mut frames) = bytes.get(10..10 + length) else {
        return;
    };
    if bytes[5] & 0x40 != 0 && frames.len() >= 4 {
        let offset = if v4 {
            syncsafe(&frames[..4])
        } else {
            Some(4 + u32::from_be_bytes(frames[..4].try_into().unwrap()) as usize)
        };
        let Some(rest) = offset.and_then(|offset| frames.get(offset..)) else {
            return;
        };
        frames = rest;
    }
    while frames.len() >= 10 && tags.len() < MAX_FIELDS {
        let Some(length) = (if v4 {
            syncsafe(&frames[4..8])
        } else {
            Some(u32::from_be_bytes(frames[4..8].try_into().unwrap()) as usize)
        }) else {
            break;
        };
        let Some(value) = frames.get(10..10 + length) else {
            break;
        };
        let id = &frames[..4];
        if id == b"\0\0\0\0" {
            break;
        }
        if frames[9] == 0
            && !value.is_empty()
            && value.len() <= MAX_CHUNK
            && (id.starts_with(b"T") || matches!(id, b"COMM" | b"USLT" | b"WXXX"))
        {
            let skip = if matches!(id, b"COMM" | b"USLT") {
                4
            } else {
                1
            };
            let text = decode_id3(value[0], value.get(skip..).unwrap_or_default());
            let text: Vec<_> = text.split('\0').map(str::trim).collect();
            let (key, values) = match id {
                b"TXXX" | b"WXXX" => (text[0], &text[1..]),
                b"COMM" => ("comment", &text[1..]),
                b"USLT" => ("lyrics", &text[1..]),
                _ => (id3_name(id), &text[..]),
            };
            let value = values
                .iter()
                .copied()
                .filter(|item| !item.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            if !key.is_empty() && !value.is_empty() {
                let entry = tags.entry(key.chars().take(192).collect()).or_default();
                if entry.is_empty() {
                    *entry = value.chars().take(MAX_TEXT).collect();
                } else if entry != &value {
                    *entry = format!("{entry} · {value}")
                        .chars()
                        .take(MAX_TEXT)
                        .collect();
                }
            }
        }
        frames = &frames[10 + length..];
    }
}

fn decode_id3(encoding: u8, value: &[u8]) -> String {
    match encoding {
        0 => value.iter().copied().map(char::from).collect(),
        1 | 2 => {
            let little = encoding == 1 && value.starts_with(&[0xff, 0xfe]);
            let value = if encoding == 1 {
                value.get(2..).unwrap_or_default()
            } else {
                value
            };
            let decoded = value.as_chunks::<2>().0.iter().map(|pair| {
                if little {
                    u16::from_le_bytes(*pair)
                } else {
                    u16::from_be_bytes(*pair)
                }
            });
            char::decode_utf16(decoded)
                .map(|part| part.unwrap_or(char::REPLACEMENT_CHARACTER))
                .filter(|character| *character != '\u{feff}')
                .collect()
        }
        3 => String::from_utf8_lossy(value).into_owned(),
        _ => String::new(),
    }
}

fn id3_name(id: &[u8]) -> &str {
    match id {
        b"TIT2" => "title",
        b"TPE1" => "artist",
        b"TPE2" => "album_artist",
        b"TALB" => "album",
        b"TIT1" => "grouping",
        b"TIT3" => "subtitle",
        b"TCOM" => "composer",
        b"TEXT" => "lyricist",
        b"TCON" => "genre",
        b"TDRC" | b"TYER" => "date",
        b"TDOR" => "original_date",
        b"TRCK" => "track",
        b"TPOS" => "disc",
        b"TCOP" => "copyright",
        b"TPUB" => "publisher",
        b"TSRC" => "isrc",
        b"TBPM" => "bpm",
        b"TENC" => "encoded_by",
        b"TSSE" => "encoder",
        b"TLAN" => "language",
        b"TMOO" => "mood",
        _ => std::str::from_utf8(id).unwrap_or(""),
    }
}

pub fn probe_tags(wave: &mut Wave) -> Result<BTreeMap<String, String>> {
    let mut tags = BTreeMap::new();
    for chunk in wave.chunks.clone() {
        match &chunk.id {
            b"fmt " | b"data" | b"ds64" | b"JUNK" | b"PAD " | b"fact" | b"cue " | b"smpl"
            | b"iXML" | b"ixml" => (),
            b"LIST" => parse_info(&wave.payload(chunk, MAX_CHUNK)?, &mut tags)?,
            b"bext" => {
                let bytes = wave.payload(chunk, MAX_CHUNK)?;
                ensure!(bytes.len() >= 602, "Incomplete BWF metadata");
                for (name, start, end) in [
                    ("comment", 0, 256),
                    ("encoded_by", 256, 288),
                    ("originator_reference", 288, 320),
                    ("date", 320, 330),
                    ("creation_time", 330, 338),
                    ("coding_history", 602, bytes.len()),
                ] {
                    insert_probe(&mut tags, name, c_text(&bytes[start..end]))?;
                }
                insert_probe(&mut tags, "time_reference", le_u64(&bytes, 338).to_string())?;
                let umid = &bytes[348..412];
                if le_u16(&bytes, 346) >= 1 && umid.iter().any(|&byte| byte != 0) {
                    let used = if umid[32..].iter().all(|&byte| byte == 0) {
                        32
                    } else {
                        64
                    };
                    insert_probe(&mut tags, "umid", format!("0x{}", hex(&umid[..used])))?;
                }
            }
            _ => anyhow::bail!("Unrecognized WAV metadata chunk"),
        }
    }
    Ok(tags)
}

fn parse_info(bytes: &[u8], tags: &mut BTreeMap<String, String>) -> Result<()> {
    let mut data = bytes
        .strip_prefix(b"INFO")
        .context("Unsupported RIFF LIST type")?;
    while !data.is_empty() {
        ensure!(data.len() >= 8, "Incomplete RIFF INFO entry");
        let end = 8 + usize::try_from(le_u32(data, 4))?;
        ensure!(end <= data.len(), "Truncated RIFF INFO entry");
        let name = match &data[..4] {
            b"IART" => "artist",
            b"ICMT" => "comment",
            b"ICOP" => "copyright",
            b"ICRD" => "date",
            b"IGNR" => "genre",
            b"ILNG" => "language",
            b"INAM" => "title",
            b"IPRD" => "album",
            b"IPRT" | b"ITRK" => "track",
            b"ISFT" => "encoder",
            b"ISMP" => "timecode",
            b"ITCH" => "encoded_by",
            raw => {
                ensure!(
                    raw.iter().all(|byte| byte.is_ascii_graphic()),
                    "Unsupported RIFF tag"
                );
                std::str::from_utf8(raw)?
            }
        };
        insert_probe(tags, name, c_text(&data[8..end]))?;
        data = &data[(end + end % 2).min(data.len())..];
    }
    Ok(())
}

fn insert_probe(tags: &mut BTreeMap<String, String>, name: &str, value: String) -> Result<()> {
    if !value.is_empty() {
        ensure!(
            tags.get(name).is_none_or(|prior| prior == &value),
            "Overlapping RIFF tags require the compatibility probe"
        );
        tags.insert(name.to_owned(), value);
    }
    Ok(())
}

pub fn details(path: &Path) -> Result<Value> {
    let mut wave = Wave::open(path)?;
    ensure!(wave.complete, "Incomplete WAV metadata");
    let mut result = Map::new();
    for chunk in wave.chunks.clone() {
        if chunk.size > MAX_CHUNK as u64 {
            continue;
        }
        let kind = chunk.id.map(|byte| byte.to_ascii_lowercase());
        let name = match &kind {
            b"bext" => "bwf",
            b"ixml" => "ixml",
            b"cue " => "markers",
            b"smpl" => "loops",
            _ => continue,
        };
        let bytes = wave.payload(chunk, MAX_CHUNK)?;
        let value = match &kind {
            b"bext" => json!(bext(&bytes)),
            b"ixml" => json!(ixml(&bytes)?),
            b"cue " if bytes.len() >= 4 => {
                let length = le_u32(&bytes, 0) as usize;
                json!(
                    bytes[4..]
                        .as_chunks::<24>()
                        .0
                        .iter()
                        .take(length.min(MAX_FIELDS))
                        .map(|marker| json!({"id":le_u32(marker, 0),"sample":le_u32(marker, 20)}))
                        .collect::<Vec<_>>()
                )
            }
            b"smpl" if bytes.len() >= 36 => {
                let length = le_u32(&bytes, 28) as usize;
                json!(
                    bytes[36..]
                        .as_chunks::<24>()
                        .0
                        .iter()
                        .take(length.min(MAX_FIELDS))
                        .map(|item| json!({"id":le_u32(item, 0),"start":le_u32(item, 8),
                                       "end":le_u32(item, 12),"count":le_u32(item, 20)}))
                        .collect::<Vec<_>>()
                )
            }
            _ => continue,
        };
        result.insert(name.into(), value);
    }
    Ok(Value::Object(result))
}

fn bext(bytes: &[u8]) -> BTreeMap<String, String> {
    let mut tags = BTreeMap::new();
    if bytes.len() < 348 {
        return tags;
    }
    for (name, start, end) in [
        ("description", 0, 256),
        ("originator", 256, 288),
        ("originator_reference", 288, 320),
        ("origination_date", 320, 330),
        ("origination_time", 330, 338),
        ("coding_history", 602, bytes.len()),
    ] {
        if let Some(field) = bytes.get(start..end) {
            add_field(&mut tags, name, &c_text(field));
        }
    }
    let version = le_u16(bytes, 346);
    add_field(&mut tags, "time_reference", &le_u64(bytes, 338).to_string());
    add_field(&mut tags, "version", &version.to_string());
    if version >= 1
        && let Some(umid) = bytes.get(348..412)
        && umid.iter().any(|&byte| byte != 0)
    {
        add_field(&mut tags, "umid", &hex(umid));
    }
    if version >= 2 && bytes.len() >= 422 {
        for (index, name) in [
            "loudness_value",
            "loudness_range",
            "max_true_peak",
            "max_momentary",
            "max_short_term",
        ]
        .into_iter()
        .enumerate()
        {
            let value = le_u16(bytes, 412 + 2 * index) as i16;
            if value != i16::MAX {
                add_field(&mut tags, name, &format!("{:.2}", f64::from(value) / 100.0));
            }
        }
    }
    tags
}

fn c_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.split(|&byte| byte == 0).next().unwrap_or_default()).into_owned()
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    bytes
        .iter()
        .flat_map(|&byte| {
            [
                char::from(DIGITS[usize::from(byte >> 4)]),
                char::from(DIGITS[usize::from(byte & 15)]),
            ]
        })
        .collect()
}

fn add_field(fields: &mut BTreeMap<String, String>, name: &str, value: &str) {
    if fields.len() >= MAX_FIELDS {
        return;
    }
    let value: String = value.trim().chars().take(MAX_TEXT).collect();
    if value.is_empty() || name.is_empty() {
        return;
    }
    let key: String = name.chars().take(192).collect();
    if let Some(previous) = fields.get_mut(&key) {
        if previous != &value {
            *previous = format!("{previous} · {value}")
                .chars()
                .take(MAX_TEXT)
                .collect();
        }
    } else {
        fields.insert(key, value);
    }
}

struct Node {
    name: String,
    text: String,
    attributes: Vec<(String, String)>,
    children: Vec<Node>,
}

fn node(element: &BytesStart<'_>) -> Result<Node> {
    let name = element.name().as_ref().to_owned();
    ensure!(
        !name.contains(':'),
        "Namespaced iXML requires the compatibility reader"
    );
    let mut attributes = Vec::new();
    for item in element.attributes() {
        let attribute = item?;
        let key = attribute.key.as_ref().to_owned();
        ensure!(
            key != "xmlns" && !key.contains(':'),
            "Namespaced iXML attribute"
        );
        attributes.push((
            key,
            attribute
                .normalized_value(XmlVersion::Implicit1_0)?
                .into_owned(),
        ));
    }
    Ok(Node {
        name,
        text: String::new(),
        attributes,
        children: Vec::new(),
    })
}

fn ixml(bytes: &[u8]) -> Result<BTreeMap<String, String>> {
    let text = std::str::from_utf8(bytes)?.trim_end_matches('\0');
    let mut reader = Reader::from_str(text);
    let mut nodes = Vec::<Node>::new();
    let mut root = None;
    let mut count = 0;
    loop {
        let event = reader.read_event()?;
        match &event {
            Event::Start(element) | Event::Empty(element) => {
                count += 1;
                ensure!(
                    count <= 8192 && nodes.len() < 64,
                    "iXML exceeds native limits"
                );
                let entry = node(element)?;
                if matches!(event, Event::Start(_)) {
                    nodes.push(entry);
                } else if let Some(parent) = nodes.last_mut() {
                    parent.children.push(entry);
                } else {
                    ensure!(root.replace(entry).is_none(), "Multiple iXML roots");
                }
            }
            Event::End(_) => {
                let entry = nodes.pop().context("Unmatched iXML closing tag")?;
                if let Some(parent) = nodes.last_mut() {
                    parent.children.push(entry);
                } else {
                    ensure!(root.replace(entry).is_none(), "Multiple iXML roots");
                }
            }
            Event::Text(value) => {
                let text = value.xml10_content();
                ensure!(
                    !nodes.is_empty() || text.trim().is_empty(),
                    "Text outside the iXML root"
                );
                append_text(&mut nodes, &text);
            }
            Event::CData(value) => {
                ensure!(!nodes.is_empty(), "CDATA outside the iXML root");
                append_text(&mut nodes, &value.xml10_content());
            }
            Event::GeneralRef(value) => {
                ensure!(!nodes.is_empty(), "Entity outside the iXML root");
                if let Some(character) = value.resolve_char_ref()? {
                    append_text(&mut nodes, character.encode_utf8(&mut [0; 4]));
                } else {
                    append_text(
                        &mut nodes,
                        quick_xml::escape::resolve_predefined_entity(value.as_ref())
                            .context("Unsupported iXML reference")?,
                    );
                }
            }
            Event::DocType(_) => return Ok(BTreeMap::new()),
            Event::Eof => break,
            _ => (),
        }
    }
    ensure!(nodes.is_empty(), "Incomplete iXML document");
    let mut fields = BTreeMap::new();
    collect_xml(&root.context("Missing iXML root")?, "", 0, &mut fields);
    Ok(fields)
}

fn append_text(nodes: &mut [Node], text: &str) {
    if let Some(node) = nodes.last_mut()
        && node.children.is_empty()
    {
        node.text.push_str(text);
    }
}

fn collect_xml(node: &Node, path: &str, depth: usize, fields: &mut BTreeMap<String, String>) {
    if depth > 12 || fields.len() >= MAX_FIELDS {
        return;
    }
    add_field(
        fields,
        if path.is_empty() { &node.name } else { path },
        &node.text,
    );
    let prefix = if path.is_empty() {
        String::new()
    } else {
        format!("{path}/")
    };
    for (key, value) in &node.attributes {
        add_field(fields, &format!("{prefix}@{key}"), value);
    }
    let mut totals = HashMap::new();
    for child in &node.children {
        *totals.entry(child.name.as_str()).or_insert(0) += 1;
    }
    let mut seen = HashMap::new();
    for child in &node.children {
        let name = child.name.as_str();
        let key = if totals[name] > 1 {
            let count = seen.entry(name).or_insert(0);
            *count += 1;
            format!("{prefix}{name}[{count}]")
        } else {
            format!("{prefix}{name}")
        };
        collect_xml(child, &key, depth + 1, fields);
    }
}
