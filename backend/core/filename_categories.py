"""Conservative, offline categories derived from the source filename."""

import re
import unicodedata
from pathlib import PurePath

from config import load_shared_manifest


_CAMEL_BOUNDARY = re.compile(r"(?<=[a-z])(?=[A-Z])|(?<=[A-Z])(?=[A-Z][a-z])")
_WORDS = re.compile(r"[^\W\d_]+")

# Category IDs are persisted in the catalog index. Rebuild the index in a
# schema migration when changing these rules.
_RULES = load_shared_manifest("filename_categories.json")
_WORD_CATEGORY = {word: rule["category"] for rule in _RULES for word in rule["words"]}
_PHRASE_CATEGORY = {phrase: rule["category"] for rule in _RULES for phrase in rule["phrases"]}
_CJK_CATEGORY = {term: rule["category"] for rule in _RULES for term in rule["cjk"]}
_CJK_TERMS = re.compile("|".join(map(re.escape, sorted(_CJK_CATEGORY, key=len, reverse=True))))


def filename_category(filename: str) -> str:
    stem = unicodedata.normalize("NFKC", PurePath(filename).stem)
    words = _WORDS.findall(_CAMEL_BOUNDARY.sub(" ", stem).casefold())
    matches = {_WORD_CATEGORY[word] for word in words if word in _WORD_CATEGORY}
    matches.update(
        _PHRASE_CATEGORY[phrase]
        for a, b in zip(words, words[1:])
        if (phrase := f"{a} {b}") in _PHRASE_CATEGORY
    )
    matches.update(_CJK_CATEGORY[term] for term in _CJK_TERMS.findall(stem))
    return matches.pop() if len(matches) == 1 else ""
