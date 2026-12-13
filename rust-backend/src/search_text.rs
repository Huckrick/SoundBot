// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;

use icu_normalizer::ComposingNormalizer;
use icu_properties::{
    CodePointMapData,
    props::{GeneralCategory, GeneralCategoryGroup},
};
use serde::Deserialize;

const CATEGORIES: &str = include_str!("../../config/filename_categories.json");

// Differences between Python 3.12's full Unicode case fold and simple lowercase.
static FOLDS: LazyLock<HashMap<char, &str>> = LazyLock::new(|| {
    include_str!("casefold.tsv")
        .lines()
        .map(|line| {
            let (point, folded) = line.split_once('\t').expect("Case fold table");
            let code = u32::from_str_radix(point, 16).expect("Case fold code point");
            (char::from_u32(code).expect("Unicode character"), folded)
        })
        .collect()
});

pub fn fold(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for ch in text.chars() {
        if let Some(replacement) = FOLDS.get(&ch) {
            output.push_str(replacement);
        } else {
            output.extend(ch.to_lowercase());
        }
    }
    output
}

pub fn normalize(text: &str) -> String {
    fold(&ComposingNormalizer::new_nfkc().normalize(text))
}

pub fn is_word(ch: char) -> bool {
    let kind = CodePointMapData::<GeneralCategory>::new().get(ch);
    GeneralCategoryGroup::Letter.contains(kind) || GeneralCategoryGroup::Number.contains(kind)
}

pub fn is_cjk(ch: char) -> bool {
    ('\u{3400}'..='\u{9fff}').contains(&ch)
}

pub fn terms(text: &str) -> String {
    let normalized = normalize(text);
    let mut tokens: Vec<&str> = normalized
        .split(|ch| !is_word(ch))
        .filter(|word| !word.is_empty())
        .collect();
    for segment in normalized
        .split(|ch| !is_cjk(ch))
        .filter(|segment| !segment.is_empty())
    {
        let positions: Vec<_> = segment
            .char_indices()
            .map(|(offset, _)| offset)
            .chain(std::iter::once(segment.len()))
            .collect();
        tokens.extend(
            positions
                .windows(2)
                .map(|group| &segment[group[0]..group[1]]),
        );
        tokens.extend(
            positions
                .windows(3)
                .map(|group| &segment[group[0]..group[2]]),
        );
    }
    let mut seen = HashSet::new();
    tokens.retain(|word| seen.insert(*word));
    tokens.join(" ")
}

#[derive(Deserialize)]
struct Category {
    category: &'static str,
    words: Vec<&'static str>,
    phrases: Vec<&'static str>,
    cjk: Vec<&'static str>,
}

static RULES: LazyLock<Vec<Category>> =
    LazyLock::new(|| serde_json::from_str(CATEGORIES).expect("Shared filename category manifest"));

pub fn category(filename: &str) -> &'static str {
    let stem = Path::new(filename)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let stem = ComposingNormalizer::new_nfkc().normalize(stem);
    let characters: Vec<char> = stem.chars().collect();
    let mut separated = String::with_capacity(stem.len());
    for (index, &ch) in characters.iter().enumerate() {
        if index > 0 && ch.is_ascii_uppercase() {
            let prev = characters[index - 1];
            let next = characters.get(index + 1);
            if prev.is_ascii_lowercase()
                || (prev.is_ascii_uppercase() && next.is_some_and(char::is_ascii_lowercase))
            {
                separated.push(' ');
            }
        }
        separated.push(ch);
    }
    let folded = fold(&separated);
    let words: Vec<_> = folded
        .split(|ch| {
            !is_word(ch)
                || CodePointMapData::<GeneralCategory>::new().get(ch)
                    == GeneralCategory::DecimalNumber
        })
        .filter(|word| !word.is_empty())
        .collect();
    let mut matches = HashSet::new();
    for rule in RULES.iter() {
        if words.iter().any(|word| rule.words.contains(word))
            || words.windows(2).any(|pair| {
                rule.phrases
                    .contains(&format!("{} {}", pair[0], pair[1]).as_str())
            })
        {
            matches.insert(rule.category);
        }
    }
    // Match the longest term at each position, like the ordered alternation
    // in the compatibility implementation.
    let mut remaining = stem.as_ref();
    while let Some(ch) = remaining.chars().next() {
        let found = RULES
            .iter()
            .flat_map(|rule| rule.cjk.iter().map(move |word| (*word, rule.category)))
            .filter(|(word, _)| remaining.starts_with(word))
            .max_by_key(|(word, _)| word.len());
        if let Some((word, name)) = found {
            matches.insert(name);
            remaining = &remaining[word.len()..];
        } else {
            remaining = &remaining[ch.len_utf8()..];
        }
    }
    if matches.len() == 1 {
        matches.into_iter().next().unwrap_or("")
    } else {
        ""
    }
}
