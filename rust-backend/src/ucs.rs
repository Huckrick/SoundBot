// SPDX-License-Identifier: GPL-3.0-or-later
//! Universal Category System fields follow https://universalcategorysystem.com/.
//! A user-supplied workbook augments SoundBot's built-in search synonyms.

mod archive;

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result, bail, ensure};
use quick_xml::{
    Reader, XmlVersion,
    events::{BytesStart, Event},
};
use serde::Deserialize;

use self::archive::Archive;
use crate::search_text::{fold, normalize};

#[derive(Default)]
pub(crate) struct Workbook {
    synonyms: Vec<(String, Vec<String>)>,
    codes: HashMap<String, String>,
}

#[derive(Deserialize)]
struct Terms {
    precise: Vec<(String, Vec<String>)>,
    related: Vec<(String, Vec<(String, f64)>)>,
}

static TERMS: LazyLock<Terms> = LazyLock::new(|| {
    serde_json::from_str(include_str!("ucs_terms.json")).expect("Built-in Chinese search synonyms")
});

impl Workbook {
    pub(crate) fn for_profile(profile: &Path) -> Self {
        let path = std::env::var_os("SOUNDBOT_UCS_PATH")
            .map_or_else(|| profile.join("ucs-keywords.xlsx"), PathBuf::from);
        match File::open(&path) {
            Ok(file) => Self::read(file).unwrap_or_else(|failure| {
                eprintln!("Cannot load local UCS workbook: {failure:#}");
                Self::default()
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => {
                eprintln!("Cannot open local UCS workbook: {error}");
                Self::default()
            }
        }
    }

    fn read(input: impl Read) -> Result<Self> {
        const MAX_ARCHIVE: u64 = 32 * 1024 * 1024;
        let mut bytes = Vec::new();
        input.take(MAX_ARCHIVE + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_ARCHIVE,
            "UCS workbook exceeds the size limit"
        );
        let archive = Archive::new(&bytes)?;
        let workbook = archive
            .read("xl/workbook.xml")?
            .context("Missing UCS workbook manifest")?;
        let mut relation = None;
        elements(&workbook, |start| {
            if relation.is_none() && start.local_name().as_ref() == "sheet" {
                relation = attribute(start, "id")?;
            }
            Ok(())
        })?;
        let Some(relation) = relation else {
            return Ok(Self::default());
        };
        let relationships = archive
            .read("xl/_rels/workbook.xml.rels")?
            .context("Missing UCS workbook relationships")?;
        let mut target = None;
        elements(&relationships, |start| {
            if start.local_name().as_ref() == "Relationship"
                && attribute(start, "Id")?.as_deref() == Some(&relation)
            {
                ensure!(
                    target.is_none()
                        && attribute(start, "TargetMode")?.as_deref() != Some("External"),
                    "Invalid UCS worksheet target"
                );
                target = attribute(start, "Target")?;
            }
            Ok(())
        })?;
        let target = target.context("Missing UCS worksheet target")?;
        let mut location = if target.starts_with('/') {
            Vec::new()
        } else {
            vec!["xl"]
        };
        for part in target
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
        {
            if part == ".." {
                ensure!(location.pop().is_some(), "Invalid UCS worksheet path");
            } else {
                location.push(part);
            }
        }
        let sheet = archive
            .read(&location.join("/"))?
            .context("Missing UCS worksheet")?;
        let shared = archive
            .read("xl/sharedStrings.xml")?
            .map(|xml| shared_strings(&xml))
            .transpose()?
            .unwrap_or_default();
        let mut workbook = Self::default();
        let mut headers = HashMap::new();
        let mut positions = HashMap::new();
        rows(&sheet, &shared, |row, mut cells| {
            if row == 3 {
                headers = cells
                    .into_iter()
                    .map(|(key, value)| (value.trim().to_owned(), key))
                    .collect();
            } else if row > 3 {
                let mut take = |header| {
                    headers
                        .get(header)
                        .and_then(|key| cells.remove(key))
                        .map(|text| text.trim().to_owned())
                        .filter(|text| !text.is_empty() && text != "nan")
                };
                if let Some(code) = take("CatID") {
                    workbook.codes.insert(fold(&code), code);
                }
                let Some(words) = take("Synonyms - Comma Separated") else {
                    return;
                };
                let words = words
                    .split(',')
                    .map(str::trim)
                    .filter(|word| !word.is_empty())
                    .map(str::to_lowercase)
                    .collect::<Vec<_>>();
                for category in [take("Category_zh"), take("SubCategory_zh")]
                    .into_iter()
                    .flatten()
                {
                    let index = *positions.entry(category.clone()).or_insert_with(|| {
                        workbook.synonyms.push((category, Vec::new()));
                        workbook.synonyms.len() - 1
                    });
                    let synonyms = &mut workbook.synonyms[index].1;
                    for word in &words {
                        if !synonyms.contains(word) {
                            synonyms.push(word.clone());
                        }
                    }
                }
            }
        })?;
        Ok(workbook)
    }

    pub(crate) fn category(&self, filename: &Path) -> Option<&str> {
        let stem = filename.file_stem()?.to_str()?;
        let prefix = stem.split('_').next().unwrap_or("");
        self.codes.get(&fold(prefix)).map(String::as_str)
    }

    pub(crate) fn expand(&self, query: &str) -> Vec<String> {
        let query = normalize(query);
        let mut output = Vec::new();
        let mut seen = HashSet::new();
        let mut matched = HashSet::new();
        let mut add = |word: &str| {
            if output.len() < 11
                && word.chars().count() > 1
                && word != query
                && seen.insert(word.to_owned())
            {
                output.push(word.to_owned());
            }
        };
        for (term, words) in &TERMS.precise {
            if query.contains(term) {
                matched.insert(term.as_str());
                for word in words {
                    add(word);
                }
            }
        }
        for (term, related) in &TERMS.related {
            if query.contains(term) {
                for (name, weight) in related {
                    if let Some((_, words)) =
                        self.synonyms.iter().find(|(category, _)| category == name)
                        && matched.insert(name.as_str())
                    {
                        for word in words.iter().take(((5.0 * weight) as usize).max(2)) {
                            add(word);
                        }
                    }
                }
            }
        }
        for (category, words) in &self.synonyms {
            if query.contains(category) && !matched.contains(category.as_str()) {
                for word in words.iter().take(3) {
                    add(word);
                }
            }
        }
        output
    }
}

fn attribute(element: &BytesStart<'_>, name: &str) -> Result<Option<String>> {
    for item in element.attributes() {
        let item = item?;
        if item.key.local_name().as_ref() == name {
            return Ok(Some(
                item.normalized_value(XmlVersion::Implicit1_0)?.into_owned(),
            ));
        }
    }
    Ok(None)
}

fn elements(xml: &[u8], mut read: impl FnMut(&BytesStart<'_>) -> Result<()>) -> Result<()> {
    let mut reader = Reader::from_reader(xml);
    loop {
        match reader.read_event()? {
            Event::Start(node) | Event::Empty(node) => read(&node)?,
            Event::Eof => return Ok(()),
            Event::DocType(_) => bail!("Unexpected UCS XML document type"),
            _ => {}
        }
    }
}

fn text(event: &Event<'_>, value: &mut String) -> Result<()> {
    match event {
        Event::Text(text) => value.push_str(&text.xml10_content()),
        Event::CData(text) => value.push_str(&text.xml10_content()),
        Event::GeneralRef(entity) => {
            if let Some(character) = entity.resolve_char_ref()? {
                value.push(character);
            } else {
                value.push_str(
                    quick_xml::escape::resolve_predefined_entity(entity.as_ref())
                        .context("Unsupported UCS XML reference")?,
                );
            }
        }
        _ => {}
    }
    Ok(())
}

fn shared_strings(xml: &[u8]) -> Result<Vec<String>> {
    let mut strings = Vec::new();
    let mut reader = Reader::from_reader(xml);
    let mut capture = false;
    let mut value = String::new();
    loop {
        let event = reader.read_event()?;
        match &event {
            Event::Start(node) if node.local_name().as_ref() == "t" => capture = true,
            Event::End(node) if node.local_name().as_ref() == "t" => capture = false,
            Event::End(node) if node.local_name().as_ref() == "si" => {
                strings.push(std::mem::take(&mut value))
            }
            Event::Empty(node) if node.local_name().as_ref() == "si" => strings.push(String::new()),
            Event::DocType(_) => bail!("Unexpected UCS XML document type"),
            Event::Eof => return Ok(strings),
            _ if capture => text(&event, &mut value)?,
            _ => {}
        }
    }
}

fn rows(
    xml: &[u8],
    shared: &[String],
    mut row: impl FnMut(usize, HashMap<String, String>),
) -> Result<()> {
    let mut reader = Reader::from_reader(xml);
    let mut capture = false;
    let mut value = String::new();
    let mut row_number = 0;
    let mut cells = HashMap::new();
    let mut cell = (String::new(), String::new());
    loop {
        let event = reader.read_event()?;
        match &event {
            Event::Start(node) if node.local_name().as_ref() == "row" => {
                row_number = attribute(node, "r")?
                    .map(|index| index.parse::<usize>())
                    .transpose()?
                    .unwrap_or(row_number + 1);
            }
            Event::Start(node) if node.local_name().as_ref() == "c" => {
                cell = (
                    attribute(node, "r")?
                        .unwrap_or_default()
                        .trim_end_matches(|ch: char| ch.is_ascii_digit())
                        .to_owned(),
                    attribute(node, "t")?.unwrap_or_default(),
                );
                value.clear();
            }
            Event::Start(node) if matches!(node.local_name().as_ref(), "t" | "v") => capture = true,
            Event::End(node) if matches!(node.local_name().as_ref(), "t" | "v") => capture = false,
            Event::End(node) if node.local_name().as_ref() == "c" => {
                if cell.1 == "s" && !value.is_empty() {
                    value = shared
                        .get(value.parse::<usize>()?)
                        .context("Invalid shared UCS string index")?
                        .clone();
                }
                cells.insert(std::mem::take(&mut cell.0), std::mem::take(&mut value));
            }
            Event::End(node) if node.local_name().as_ref() == "row" => {
                row(row_number, std::mem::take(&mut cells))
            }
            Event::DocType(_) => bail!("Unexpected UCS XML document type"),
            Event::Eof => return Ok(()),
            _ if capture => text(&event, &mut value)?,
            _ => {}
        }
    }
}
