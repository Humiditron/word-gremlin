#!/usr/bin/env python3
######################################################
#||                                                ||#
#||  File:       build_dict_db.py                  ||#
#||  Abstract:   Kaikki dict.db & FST builder.     ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

"""Build single-source Kaikki SQLite dictionary (dict.db) and compile lexicon.fst."""

__all__ = [
    "CURATED_OVERRIDES",
    "compile_fst",
    "double_metaphone",
    "extract_domain",
    "extract_example",
    "extract_hyphenation",
    "extract_sound_signals",
    "find_local_kaikki",
    "main",
    "open_kaikki_stream",
    "parse_kaikki",
    "strip_etymology_tree",
]

import argparse
import contextlib
import gzip
import json
import re
import sqlite3
import subprocess
import sys
from pathlib import Path
from typing import Any, TextIO

MIN_DICT_ENTRIES = 50_000
MAX_SENSES_PER_WORD = 12
MAX_THESAURUS_ITEMS = 12
MAX_POS_PER_WORD = 6

# pos_mask bits (u16)
POS_NOUN = 1
POS_VERB = 2
POS_ADJ = 4
POS_ADV = 8
POS_PRON = 16
POS_PREP = 32
POS_CONJ = 64
POS_DET = 128

POS_BIT_MAP = {
    "noun": POS_NOUN,
    "verb": POS_VERB,
    "adj": POS_ADJ,
    "adjective": POS_ADJ,
    "adv": POS_ADV,
    "adverb": POS_ADV,
    "pron": POS_PRON,
    "pronoun": POS_PRON,
    "prep": POS_PREP,
    "preposition": POS_PREP,
    "conj": POS_CONJ,
    "conjunction": POS_CONJ,
    "det": POS_DET,
    "determiner": POS_DET,
    "article": POS_DET,
}

# flags bits (u16)
FLAG_OBSOLETE_ARCHAIC = 1
FLAG_RARE = 2
FLAG_SLANG = 4
FLAG_KNOWN_MISSPELLING = 8
FLAG_PROPER_NOUN = 16

OBSOLETE_TAGS = {"obsolete", "archaic", "dated", "pronunciation-spelling"}
RARE_TAGS = {"rare"}
SLANG_TAGS = {"slang", "informal", "colloquial"}
MISSPELLING_TAGS = {"misspelling"}
VARIANT_FORM_TAGS = {
    "alternative",
    "obsolete",
    "archaic",
    "pronunciation-spelling",
    "misspelling",
}

EXCLUDED_WORDS = {"grammer"}
MISSPELLING_GLOSS_RE = re.compile(r"^\s*misspelling of\s+([A-Za-z'-]+)", re.IGNORECASE)
ETYMOLOGY_PREFIXES = (
    "From ",
    "Borrowed ",
    "Inherited ",
    "Learned ",
    "Coined ",
    "Blend ",
    "Back-formation ",
    "Calque ",
    "Clipping ",
    "Abbreviation ",
    "Initialism ",
    "Acronym ",
    "Onomatopoeic",
    "By surface analysis",
)

CURATED_OVERRIDES = [
    (
        "definitely",
        "adverb",
        "/ˈdɛf.ɪ.nɪt.li/",
        "def·i·nite·ly",
        [
            {
                "pos": "adverb",
                "domain": "",
                "gloss": "Without doubt; certainly.",
                "example": "",
            }
        ],
        {"syn": ["undoubtedly", "surely"], "ant": ["doubtfully"], "related": []},
        "",
        POS_ADV,
        1500,
    ),
    (
        "grammar",
        "noun",
        "/ˈɡræm.ər/",
        "gram·mar",
        [
            {
                "pos": "noun",
                "domain": "",
                "gloss": "The rules and structure of a language.",
                "example": "",
            }
        ],
        {"syn": ["syntax", "usage"], "ant": [], "related": []},
        "",
        POS_NOUN,
        1500,
    ),
    (
        "gremlin",
        "noun",
        "/ˈɡrɛm.lɪn/",
        "grem·lin",
        [
            {
                "pos": "noun",
                "domain": "",
                "gloss": "A mischievous sprite blamed for mechanical or text glitches.",
                "example": "",
            }
        ],
        {"syn": ["imp", "sprite"], "ant": [], "related": []},
        "",
        POS_NOUN,
        1200,
    ),
    (
        "receive",
        "verb",
        "/rɪˈsiːv/",
        "re·ceive",
        [
            {
                "pos": "verb",
                "domain": "",
                "gloss": "To be given, presented with, or paid something.",
                "example": "",
            }
        ],
        {"syn": ["get", "obtain", "accept"], "ant": ["give", "send"], "related": []},
        "",
        POS_VERB,
        1500,
    ),
    (
        "separate",
        "adjective",
        "/ˈsɛp.ər.ət/",
        "sep·a·rate",
        [
            {
                "pos": "adjective",
                "domain": "",
                "gloss": "Forming or viewed as a unit apart or by itself.",
                "example": "",
            }
        ],
        {"syn": ["distinct", "detached"], "ant": ["joined", "combined"], "related": []},
        "",
        POS_ADJ,
        1500,
    ),
    (
        "occurrence",
        "noun",
        "/əˈkɜːr.əns/",
        "oc·cur·rence",
        [
            {
                "pos": "noun",
                "domain": "",
                "gloss": "An incident or event that happens.",
                "example": "",
            }
        ],
        {"syn": ["event", "happening", "instance"], "ant": [], "related": []},
        "",
        POS_NOUN,
        1200,
    ),
    (
        "accommodation",
        "noun",
        "/əˌkɒm.əˈdeɪ.ʃən/",
        "ac·com·mo·da·tion",
        [
            {
                "pos": "noun",
                "domain": "",
                "gloss": "A room, group of rooms, or building in which someone may live or stay.",
                "example": "",
            }
        ],
        {"syn": ["lodging", "housing"], "ant": [], "related": []},
        "",
        POS_NOUN,
        1200,
    ),
    (
        "embarrass",
        "verb",
        "/ɪmˈbær.əs/",
        "em·bar·rass",
        [
            {
                "pos": "verb",
                "domain": "",
                "gloss": "Cause someone to feel awkward, self-conscious, or ashamed.",
                "example": "",
            }
        ],
        {"syn": ["fluster", "discomfit"], "ant": [], "related": []},
        "",
        POS_VERB,
        1200,
    ),
    (
        "necessary",
        "adjective",
        "/ˈnɛs.əˌsɛr.i/",
        "nec·es·sar·y",
        [
            {
                "pos": "adjective",
                "domain": "",
                "gloss": "Required to be done, achieved, or present; needed.",
                "example": "",
            }
        ],
        {
            "syn": ["essential", "required"],
            "ant": ["unnecessary", "optional"],
            "related": [],
        },
        "",
        POS_ADJ,
        1500,
    ),
    (
        "privilege",
        "noun",
        "/ˈprɪv.ə.lɪdʒ/",
        "priv·i·lege",
        [
            {
                "pos": "noun",
                "domain": "",
                "gloss": "A special right, advantage, or immunity granted to a particular person or group.",
                "example": "",
            }
        ],
        {"syn": ["advantage", "entitlement"], "ant": [], "related": []},
        "",
        POS_NOUN,
        1200,
    ),
    (
        "conscience",
        "noun",
        "/ˈkɒn.ʃəns/",
        "con·science",
        [
            {
                "pos": "noun",
                "domain": "",
                "gloss": "An inner feeling or voice acting as a guide to the rightness or wrongness of one's behavior.",
                "example": "",
            }
        ],
        {"syn": ["morals", "scruples"], "ant": [], "related": []},
        "",
        POS_NOUN,
        1200,
    ),
    (
        "threshold",
        "noun",
        "/ˈθrɛʃ.oʊld/",
        "thresh·old",
        [
            {
                "pos": "noun",
                "domain": "",
                "gloss": "The magnitude or intensity that must be exceeded for a certain reaction or condition to occur.",
                "example": "",
            }
        ],
        {"syn": ["brink", "limit", "onset"], "ant": [], "related": []},
        "",
        POS_NOUN,
        1200,
    ),
    (
        "ubiquitous",
        "adjective",
        "/juːˈbɪk.wɪ.təs/",
        "u·biq·ui·tous",
        [
            {
                "pos": "adjective",
                "domain": "",
                "gloss": "Present, appearing, or found everywhere.",
                "example": "",
            }
        ],
        {"syn": ["omnipresent", "pervasive"], "ant": ["rare", "scarce"], "related": []},
        "",
        POS_ADJ,
        1200,
    ),
    (
        "deterministic",
        "adjective",
        "/dɪˌtɜː.mɪˈnɪs.tɪk/",
        "de·ter·min·is·tic",
        [
            {
                "pos": "adjective",
                "domain": "",
                "gloss": "Relating to the doctrine or behavior that all events are determined by causes external to the will.",
                "example": "",
            }
        ],
        {
            "syn": ["predictable", "causal"],
            "ant": ["random", "stochastic"],
            "related": [],
        },
        "",
        POS_ADJ,
        1200,
    ),
]

EntryRow = tuple[str, str, str, str, str, str, str, str]

_MAX_SHORT_GLOSS_CHARS = 110


def _build_short_gloss(pos: str, senses: list[dict[str, Any]]) -> str:
    """Build a compact ``(pos) gloss 1; gloss 2`` summary for Tier 1.5 prompts."""
    snippets: list[str] = []
    for sense in senses:
        raw = str(sense.get("gloss", "")).strip()
        if not raw:
            continue
        first_clause = raw.split(";")[0].split(".")[0].strip()
        if first_clause and first_clause not in snippets:
            snippets.append(first_clause)
        if len(snippets) >= 2:
            break
    if not snippets:
        return ""
    primary_pos = pos.split(",")[0].strip()
    body = "; ".join(snippets)
    combined = f"({primary_pos}) {body}" if primary_pos else body
    if len(combined) > _MAX_SHORT_GLOSS_CHARS:
        return combined[: _MAX_SHORT_GLOSS_CHARS - 3].rstrip() + "..."
    return combined


LexiconRow = tuple[str, str, int, int, str, int]


def find_local_kaikki(out_dir: Path, explicit_path: Path | None) -> Path:
    """Locate a local Kaikki English JSONL or JSONL.GZ dataset file.

    Args:
        out_dir: Target output directory for ``dict.db``.
        explicit_path: Optional user-provided Kaikki path.

    Returns:
        Path to the discovered Kaikki dataset file.

    Raises:
        FileNotFoundError: If no non-empty Kaikki dataset file is found.
    """
    if explicit_path is not None:
        if not explicit_path.is_file():
            raise FileNotFoundError(
                f"Specified Kaikki dataset not found: {explicit_path}"
            )
        return explicit_path

    repo_root = Path(__file__).resolve().parents[2]
    assets_kaikki = repo_root / "assets" / ".kaikki"
    fname = "kaikki.org-dictionary-English-words.jsonl"
    candidates = (
        assets_kaikki / fname,
        assets_kaikki / f"{fname}.gz",
        out_dir.parent / "assets" / ".kaikki" / fname,
        out_dir.parent / "assets" / ".kaikki" / f"{fname}.gz",
        out_dir / ".kaikki" / fname,
        out_dir / ".kaikki" / f"{fname}.gz",
        out_dir / "cache" / fname,
        out_dir / "cache" / f"{fname}.gz",
    )
    for candidate in candidates:
        if candidate.is_file() and candidate.stat().st_size > 0:
            return candidate
    raise FileNotFoundError(
        f"No Kaikki JSONL found in {assets_kaikki} (or {out_dir / '.kaikki'}). "
        "Place kaikki.org-dictionary-English-words.jsonl(.gz) there or pass "
        "--kaikki-path."
    )


def open_kaikki_stream(path: Path) -> TextIO:
    """Open plain ``.jsonl`` or compressed ``.jsonl.gz`` as a UTF-8 stream.

    Args:
        path: Dataset file path.

    Returns:
        Open UTF-8 text stream.
    """
    if path.suffix == ".gz":
        return gzip.open(path, "rt", encoding="utf-8")
    return path.open("rt", encoding="utf-8")


def extract_sound_signals(entry: dict[str, Any]) -> tuple[str, bool, bool]:
    """Extract preferred IPA and audio availability flags from Kaikki sounds.

    Args:
        entry: Parsed Kaikki JSON object.

    Returns:
        Tuple of ``(best_ipa, has_us_or_rp_ipa, has_audio)``.
    """
    first_ipa = ""
    rp_ipa = ""
    us_ipa = ""
    has_audio = False

    for sound in entry.get("sounds") or ():
        if not isinstance(sound, dict):
            continue
        if sound.get("audio") or sound.get("ogg_url") or sound.get("mp3_url"):
            has_audio = True
        ipa = str(sound.get("ipa") or "").strip()
        if not ipa:
            continue
        tags = set(sound.get("tags") or ())
        if not us_ipa and ("US" in tags or "General-American" in tags):
            us_ipa = ipa
        elif not rp_ipa and ("Received-Pronunciation" in tags or "UK" in tags):
            rp_ipa = ipa
        elif not first_ipa:
            first_ipa = ipa

    best_ipa = us_ipa or rp_ipa or first_ipa
    return best_ipa, bool(us_ipa or rp_ipa), has_audio


def strip_etymology_tree(raw: str) -> str:
    """Strip Kaikki's ASCII etymology tree header, keeping the prose summary.

    Args:
        raw: Raw etymology text from Kaikki.

    Returns:
        Compact prose summary truncated to 500 characters.
    """
    text = str(raw or "").strip()
    if not text:
        return ""
    if text.startswith("Etymology tree"):
        lines = text.splitlines()
        for idx, line in enumerate(lines):
            if line.strip().startswith(ETYMOLOGY_PREFIXES):
                return " ".join(" ".join(lines[idx:]).split())[:500]
        return ""
    return " ".join(text.split())[:500]


def extract_hyphenation(entry: dict[str, Any]) -> str:
    """Extract the primary hyphenation string from a Kaikki entry.

    Args:
        entry: Parsed Kaikki JSON object.

    Returns:
        Middle-dot-joined hyphenation string, or an empty string if absent.
    """
    for item in entry.get("hyphenations") or ():
        if not isinstance(item, dict):
            continue
        parts = [str(p).strip() for p in (item.get("parts") or ()) if str(p).strip()]
        if len(parts) > 1:
            return "·".join(parts)
    return ""


def extract_domain(sense: dict[str, Any]) -> str:
    """Extract a concise domain/topic label from a Kaikki sense.

    Args:
        sense: Parsed Kaikki sense dictionary.

    Returns:
        Title-cased first topic label, or an empty string.
    """
    topics = [str(t).strip() for t in (sense.get("topics") or ()) if str(t).strip()]
    return topics[0].title() if topics else ""


def extract_example(sense: dict[str, Any]) -> str:
    """Extract the first concise modern example sentence from a Kaikki sense.

    Args:
        sense: Parsed Kaikki sense dictionary.

    Returns:
        Normalized example text of at most 180 characters, or an empty string.
    """
    for ex in sense.get("examples") or ():
        if not isinstance(ex, dict) or ex.get("type") == "quotation":
            continue
        txt = " ".join(str(ex.get("text") or "").split())
        if txt and len(txt) <= 180:
            return txt
    return ""


def _append_unique_words(
    target: list[str], source: object, *, limit: int = MAX_THESAURUS_ITEMS
) -> None:
    if not isinstance(source, list):
        return
    for item in source:
        if not isinstance(item, dict):
            continue
        word = str(item.get("word") or "").strip()
        if word and word not in target and len(target) < limit:
            target.append(word)


def _extract_misspelling_target(
    sense: dict[str, Any], match: re.Match[str] | None
) -> str:
    for key in ("alt_of", "form_of"):
        refs = sense.get(key) or ()
        if refs and isinstance(refs[0], dict):
            target = str(refs[0].get("word") or "").strip().lower()
            if target:
                return target
    return match.group(1).lower() if match is not None else ""


def _parse_entry_senses(
    entry: dict[str, Any], pos: str, *, initial_flags: int
) -> tuple[int, int, str, list[dict[str, str]], list[str], list[str], list[str]]:
    entry_flags = initial_flags
    modern_sense_count = 0
    misspelling_target = ""
    parsed_senses: list[dict[str, str]] = []
    entry_syns: list[str] = []
    entry_ants: list[str] = []
    entry_rels: list[str] = []

    _append_unique_words(entry_syns, entry.get("synonyms"))
    _append_unique_words(entry_ants, entry.get("antonyms"))
    _append_unique_words(entry_rels, entry.get("related"))

    for sense in entry.get("senses") or ():
        if not isinstance(sense, dict):
            continue
        tags = {str(t).lower() for t in (sense.get("tags") or ())}
        glosses = [
            str(g).strip() for g in (sense.get("glosses") or ()) if str(g).strip()
        ]
        if not glosses:
            continue
        gloss_text = " ".join(" — ".join(glosses).split())
        m_miss = MISSPELLING_GLOSS_RE.match(gloss_text)
        if (tags & MISSPELLING_TAGS) or m_miss:
            entry_flags |= FLAG_KNOWN_MISSPELLING
            if not misspelling_target:
                misspelling_target = _extract_misspelling_target(sense, m_miss)
            continue

        if tags & OBSOLETE_TAGS:
            entry_flags |= FLAG_OBSOLETE_ARCHAIC
        else:
            modern_sense_count += 1
        if tags & RARE_TAGS:
            entry_flags |= FLAG_RARE
        if tags & SLANG_TAGS:
            entry_flags |= FLAG_SLANG

        if len(parsed_senses) < MAX_SENSES_PER_WORD:
            parsed_senses.append(
                {
                    "pos": pos,
                    "domain": extract_domain(sense),
                    "gloss": gloss_text,
                    "example": extract_example(sense),
                }
            )
        _append_unique_words(entry_syns, sense.get("synonyms"))
        _append_unique_words(entry_ants, sense.get("antonyms"))
        _append_unique_words(entry_rels, sense.get("related"))

    return (
        entry_flags,
        modern_sense_count,
        misspelling_target,
        parsed_senses,
        entry_syns,
        entry_ants,
        entry_rels,
    )


def _compute_entry_weight(
    entry: dict[str, Any],
    signals: tuple[int, int, bool, bool, bool, int],
) -> int:
    (
        entry_flags,
        modern_sense_count,
        is_proper,
        has_us_rp_ipa,
        has_audio,
        syn_count,
    ) = signals
    dampened_mask = FLAG_KNOWN_MISSPELLING | FLAG_OBSOLETE_ARCHAIC | FLAG_PROPER_NOUN
    is_dampened = (
        (entry_flags & dampened_mask) != 0 and modern_sense_count == 0
    ) or is_proper
    if is_dampened:
        return 1
    trans_count = min(len(entry.get("translations") or ()), 300)
    thes_count = syn_count + len(entry.get("derived") or ())
    return (
        100
        + min(modern_sense_count * 50, 500)
        + (150 if has_us_rp_ipa else 0)
        + (100 if has_audio else 0)
        + trans_count
        + min(thes_count * 25, 250)
    )


def _merge_lexicon(
    lexicon_agg: dict[str, list[Any]],
    word: str,
    record: list[Any],
) -> None:
    lemma, pos_bit, entry_flags, ipa, weight = record
    lex = lexicon_agg.get(word)
    if lex is None:
        lexicon_agg[word] = [lemma, pos_bit, entry_flags, ipa, weight]
        return
    lex[1] |= pos_bit
    if not lex[3] and ipa:
        lex[3] = ipa
    if weight > lex[4]:
        lex[4] = weight
        if weight > 1:
            lex[0] = ""
            lex[2] = (lex[2] | entry_flags) & ~(
                FLAG_KNOWN_MISSPELLING | FLAG_OBSOLETE_ARCHAIC
            )
    else:
        lex[2] |= entry_flags


def _merge_thesaurus_lists(
    erec: list[Any], *, syns: list[str], ants: list[str], rels: list[str]
) -> None:
    for dst_idx, src_list in ((4, syns), (5, ants), (6, rels)):
        for item in src_list:
            if item not in erec[dst_idx] and len(erec[dst_idx]) < MAX_THESAURUS_ITEMS:
                erec[dst_idx].append(item)


def _merge_entry(
    entries_agg: dict[str, list[Any]],
    word: str,
    *,
    pos: str,
    fields: list[Any],
) -> None:
    ipa, hyphenation, parsed_senses, syns, ants, rels, etymology = fields
    erec = entries_agg.get(word)
    if erec is None:
        entries_agg[word] = [
            [pos],
            ipa,
            hyphenation,
            parsed_senses[:MAX_SENSES_PER_WORD],
            syns,
            ants,
            rels,
            etymology,
        ]
        return
    if pos not in erec[0] and len(erec[0]) < MAX_POS_PER_WORD:
        erec[0].append(pos)
    erec[1] = erec[1] or ipa
    erec[2] = erec[2] or hyphenation
    senses_rem = MAX_SENSES_PER_WORD - len(erec[3])
    if senses_rem > 0:
        erec[3].extend(parsed_senses[:senses_rem])
    _merge_thesaurus_lists(erec, syns=syns, ants=ants, rels=rels)
    erec[7] = erec[7] or etymology


def _is_valid_form_word(form_word: str, lemma: str) -> bool:
    return bool(
        form_word
        and form_word != lemma
        and form_word not in EXCLUDED_WORDS
        and len(form_word) <= 64
        and "\n" not in form_word
        and " " not in form_word
    )


def _merge_form_entry(
    lexicon_agg: dict[str, list[Any]],
    form_word: str,
    lemma: str,
    *,
    meta: tuple[int, int, int],
) -> None:
    pos_bit, flags, weight = meta
    existing = lexicon_agg.get(form_word)
    if existing is None:
        lexicon_agg[form_word] = [lemma, pos_bit, flags, "", weight]
        return
    if weight <= existing[4]:
        return
    existing[1] |= pos_bit
    existing[4] = weight
    if not (flags & FLAG_KNOWN_MISSPELLING):
        existing[2] &= ~FLAG_KNOWN_MISSPELLING
        if not existing[0]:
            existing[0] = lemma


def _register_forms(
    lexicon_agg: dict[str, list[Any]],
    entry: dict[str, Any],
    word: str,
    *,
    pos_bit: int,
    weight: int,
) -> None:
    form_weight = max(1, int(weight * 0.6))
    for form_obj in entry.get("forms") or ():
        if not isinstance(form_obj, dict):
            continue
        fw = str(form_obj.get("form") or "").strip().lower()
        if not _is_valid_form_word(fw, word):
            continue
        ftags = {str(t).lower() for t in (form_obj.get("tags") or ())}
        if "table-tags" in ftags or "inflection-template" in ftags:
            continue
        is_variant_trap = bool(ftags & VARIANT_FORM_TAGS)
        _merge_form_entry(
            lexicon_agg,
            fw,
            word,
            meta=(
                pos_bit,
                FLAG_KNOWN_MISSPELLING if is_variant_trap else 0,
                1 if is_variant_trap else form_weight,
            ),
        )


def _process_kaikki_entry(
    entry: dict[str, Any],
    entries_agg: dict[str, list[Any]],
    lexicon_agg: dict[str, list[Any]],
) -> None:
    if entry.get("lang_code") != "en":
        return
    raw_word = str(entry.get("word") or "").strip()
    word = raw_word.lower()
    if (
        not word
        or word in EXCLUDED_WORDS
        or len(word) > 64
        or "\n" in word
        or "\r" in word
    ):
        return

    pos = str(entry.get("pos") or "entry").strip().lower() or "entry"
    pos_bit = POS_BIT_MAP.get(pos, 0)
    is_proper = pos == "name" or (raw_word[:1].isupper() and pos != "abbrev")
    ipa, has_us_rp_ipa, has_audio = extract_sound_signals(entry)
    hyphenation = extract_hyphenation(entry)
    etymology = strip_etymology_tree(entry.get("etymology_text") or "")

    (
        entry_flags,
        modern_sense_count,
        misspelling_target,
        parsed_senses,
        entry_syns,
        entry_ants,
        entry_rels,
    ) = _parse_entry_senses(
        entry, pos, initial_flags=FLAG_PROPER_NOUN if is_proper else 0
    )

    weight = _compute_entry_weight(
        entry,
        (
            entry_flags,
            modern_sense_count,
            is_proper,
            has_us_rp_ipa,
            has_audio,
            len(entry_syns),
        ),
    )
    lemma = misspelling_target if (entry_flags & FLAG_KNOWN_MISSPELLING) else ""
    _merge_lexicon(lexicon_agg, word, [lemma, pos_bit, entry_flags, ipa, weight])

    if parsed_senses and not is_proper and not (entry_flags & FLAG_KNOWN_MISSPELLING):
        _merge_entry(
            entries_agg,
            word,
            pos=pos,
            fields=[
                ipa,
                hyphenation,
                parsed_senses,
                entry_syns,
                entry_ants,
                entry_rels,
                etymology,
            ],
        )

    if weight > 1 and not is_proper:
        _register_forms(lexicon_agg, entry, word, pos_bit=pos_bit, weight=weight)


def parse_kaikki(kaikki_path: Path) -> tuple[list[LexiconRow], list[EntryRow]]:
    """Stream Kaikki JSONL once and build hot-path lexicon and cold-path entries.

    Args:
        kaikki_path: Path to the Kaikki English JSONL or JSONL.GZ dataset.

    Returns:
        Tuple of ``(lexicon_rows, entry_rows)`` ready for SQLite insertion.
    """
    print(f"Streaming Kaikki dataset: {kaikki_path}")
    entries_agg: dict[str, list[Any]] = {}
    lexicon_agg: dict[str, list[Any]] = {}
    lines_read = 0
    malformed_json = 0

    with open_kaikki_stream(kaikki_path) as fh:
        for raw_line in fh:
            lines_read += 1
            if lines_read % 250_000 == 0:
                print(
                    f"  ...processed {lines_read:,} Kaikki lines "
                    f"({len(entries_agg):,} lemmas, {len(lexicon_agg):,} lexicon keys)"
                )
            line = raw_line.strip()
            if not line:
                continue
            try:
                entry = json.loads(line)
            except json.JSONDecodeError:
                malformed_json += 1
                continue
            _process_kaikki_entry(entry, entries_agg, lexicon_agg)

    entry_rows = _materialize_entry_rows(entries_agg)
    lexicon_rows: list[LexiconRow] = [
        (word, lemma, pos_mask, flags, ipa, weight)
        for word, (lemma, pos_mask, flags, ipa, weight) in lexicon_agg.items()
    ]
    if malformed_json > 0:
        print(
            f"WARN: Skipped {malformed_json:,} malformed JSON lines in {kaikki_path}",
            file=sys.stderr,
        )
    print(
        f"Parsed {lines_read:,} Kaikki lines -> "
        f"{len(lexicon_rows):,} lexicon keys, {len(entry_rows):,} cold-path entries"
    )
    return lexicon_rows, entry_rows


def _materialize_entry_rows(entries_agg: dict[str, list[Any]]) -> list[EntryRow]:
    return [
        (
            word,
            ", ".join(pos_list) if pos_list else "entry",
            ipa,
            hyph,
            json.dumps(senses, separators=(",", ":"), ensure_ascii=False),
            json.dumps(
                {"syn": syn, "ant": ant, "related": rel},
                separators=(",", ":"),
                ensure_ascii=False,
            ),
            etym,
            _build_short_gloss(", ".join(pos_list) if pos_list else "entry", senses),
        )
        for word, (
            pos_list,
            ipa,
            hyph,
            senses,
            syn,
            ant,
            rel,
            etym,
        ) in entries_agg.items()
    ]


def _create_dict_tables(cur: sqlite3.Cursor) -> None:
    cur.execute("PRAGMA page_size = 8192;")
    cur.execute("PRAGMA journal_mode = OFF;")
    cur.execute("PRAGMA synchronous = OFF;")
    cur.execute("PRAGMA temp_store = MEMORY;")
    cur.execute(
        """
        CREATE TABLE lexicon (
            word TEXT PRIMARY KEY,
            lemma TEXT NOT NULL,
            pos_mask INTEGER NOT NULL,
            flags INTEGER NOT NULL,
            ipa TEXT NOT NULL,
            weight INTEGER NOT NULL
        ) WITHOUT ROWID
        """
    )
    cur.execute(
        """
        CREATE TABLE entries (
            word TEXT PRIMARY KEY,
            pos TEXT NOT NULL,
            ipa TEXT NOT NULL,
            hyphenation TEXT NOT NULL,
            senses_json TEXT NOT NULL,
            thesaurus_json TEXT NOT NULL,
            etymology TEXT NOT NULL,
            short_gloss TEXT NOT NULL DEFAULT ''
        ) WITHOUT ROWID
        """
    )
    cur.execute(
        """
        CREATE TABLE user_dictionary (
            word TEXT PRIMARY KEY,
            pos TEXT NOT NULL DEFAULT 'custom',
            definition TEXT NOT NULL DEFAULT '',
            added_at TEXT NOT NULL DEFAULT (datetime('now'))
        ) WITHOUT ROWID
        """
    )


def _insert_curated_overrides(cur: sqlite3.Cursor) -> None:
    curated_entries = [
        (
            w,
            pos,
            ipa,
            hyph,
            json.dumps(senses, separators=(",", ":"), ensure_ascii=False),
            json.dumps(thes, separators=(",", ":"), ensure_ascii=False),
            etym,
            _build_short_gloss(pos, senses),
        )
        for (w, pos, ipa, hyph, senses, thes, etym, _pm, _wt) in CURATED_OVERRIDES
    ]
    curated_lexicon = [
        (w, "", pos_mask, 0, ipa, weight)
        for (
            w,
            _pos,
            ipa,
            _hyph,
            _senses,
            _thes,
            _etym,
            pos_mask,
            weight,
        ) in CURATED_OVERRIDES
    ]
    cur.executemany(
        "INSERT OR REPLACE INTO entries "
        "(word, pos, ipa, hyphenation, senses_json, thesaurus_json, etymology, short_gloss) "
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        curated_entries,
    )
    cur.executemany(
        "INSERT OR REPLACE INTO lexicon "
        "(word, lemma, pos_mask, flags, ipa, weight) VALUES (?, ?, ?, ?, ?, ?)",
        curated_lexicon,
    )


def _write_sqlite_db(
    tmp_db_path: Path,
    lexicon_rows: list[LexiconRow],
    entry_rows: list[EntryRow],
    *,
    min_entries: int,
) -> tuple[int, int, bool]:
    if tmp_db_path.exists():
        tmp_db_path.unlink()

    with contextlib.closing(sqlite3.connect(tmp_db_path)) as conn:
        cur = conn.cursor()
        _create_dict_tables(cur)
        cur.executemany(
            "INSERT INTO lexicon (word, lemma, pos_mask, flags, ipa, weight) "
            "VALUES (?, ?, ?, ?, ?, ?)",
            lexicon_rows,
        )
        cur.executemany(
            "INSERT INTO entries "
            "(word, pos, ipa, hyphenation, senses_json, thesaurus_json, etymology, short_gloss) "
            "VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            entry_rows,
        )
        _insert_curated_overrides(cur)
        conn.commit()
        total_entries = cur.execute("SELECT COUNT(*) FROM entries").fetchone()[0]
        total_lexicon = cur.execute("SELECT COUNT(*) FROM lexicon").fetchone()[0]
        too_few = total_entries < min_entries or total_lexicon < min_entries
        if not too_few:
            cur.execute("VACUUM;")
            cur.execute("ANALYZE;")

    return total_entries, total_lexicon, too_few


_MAX_PHONETIC_LEN = 12
_PHONETIC_VOWELS = frozenset("aeiouy")
_SILENT_PREFIXES: tuple[tuple[str, str], ...] = (
    ("kn", "N"),
    ("gn", "N"),
    ("pn", "N"),
    ("wr", "R"),
    ("ps", "S"),
    ("wh", "W"),
)
_MULTI_CHAR_RULES: tuple[tuple[str, str, bool], ...] = (
    ("ough", "F", True),
    ("augh", "F", True),
    ("tion", "XN", False),
    ("sion", "XN", False),
    ("cion", "XN", False),
    ("igh", "", False),
    ("dge", "J", False),
    ("dgi", "J", False),
    ("dgy", "J", False),
    ("dg", "J", False),
    ("ph", "F", False),
    ("ck", "K", False),
    ("ch", "X", False),
    ("sh", "X", False),
    ("th", "0", False),
)
_SINGLE_CHAR_CODES: dict[str, str] = {
    "b": "B",
    "d": "D",
    "f": "F",
    "v": "F",
    "j": "J",
    "k": "K",
    "q": "K",
    "l": "L",
    "m": "M",
    "n": "N",
    "p": "P",
    "r": "R",
    "s": "S",
    "z": "S",
    "t": "T",
    "x": "KS",
}


def _push_phonetic(buf: list[str], code: str) -> None:
    for ch in code:
        if len(buf) >= _MAX_PHONETIC_LEN:
            break
        if not buf or buf[-1] != ch:
            buf.append(ch)


def _match_multi_char(
    clean: str, idx: int, *, primary: list[str], alt: list[str]
) -> int:
    tail = clean[idx:]
    for prefix, code, primary_only in _MULTI_CHAR_RULES:
        if tail.startswith(prefix):
            if code:
                _push_phonetic(primary, code)
                if not primary_only:
                    _push_phonetic(alt, code)
            return len(prefix)
    if tail.startswith("gh"):
        prev_vowel = idx > 0 and clean[idx - 1] in _PHONETIC_VOWELS
        if not prev_vowel and not tail.startswith("ght"):
            _push_phonetic(primary, "K")
            _push_phonetic(alt, "K")
        return 2
    return 0


def _single_char_code(clean: str, idx: int) -> str:
    ch = clean[idx]
    nxt = clean[idx + 1] if idx + 1 < len(clean) else ""
    if ch in _PHONETIC_VOWELS:
        return "A" if idx == 0 else ""
    if ch == "c":
        return "S" if nxt in ("e", "i", "y") else "K"
    if ch == "g":
        return "J" if nxt in ("e", "i", "y") else "K"
    if ch in ("h", "w"):
        return ch.upper() if idx == 0 and nxt in _PHONETIC_VOWELS else ""
    return _SINGLE_CHAR_CODES.get(ch, "")


def _step_phonetic(clean: str, idx: int, *, primary: list[str], alt: list[str]) -> int:
    consumed = _match_multi_char(clean, idx, primary=primary, alt=alt)
    if consumed > 0:
        return consumed
    code = _single_char_code(clean, idx)
    if code:
        _push_phonetic(primary, code)
        _push_phonetic(alt, code)
    return 1


def double_metaphone(word: str) -> tuple[str, str]:
    """Compute primary and alternate English phonetic keys mirroring ``phonetic.rs``.

    Args:
        word: Input English word or phonetic misspelling.

    Returns:
        Tuple of ``(primary, alternate)`` uppercase ASCII phonetic codes.
    """
    clean = "".join(ch.lower() for ch in word if ch.isascii() and ch.isalpha())
    if not clean:
        return ("", "")

    primary: list[str] = []
    alt: list[str] = []
    idx = 0
    matched_prefix = False
    for prefix, code in _SILENT_PREFIXES:
        if clean.startswith(prefix):
            _push_phonetic(primary, code)
            _push_phonetic(alt, code)
            idx = len(prefix)
            matched_prefix = True
            break
    if not matched_prefix and clean.startswith("x"):
        _push_phonetic(primary, "S")
        _push_phonetic(alt, "S")
        idx = 1

    while idx < len(clean) and (
        len(primary) < _MAX_PHONETIC_LEN or len(alt) < _MAX_PHONETIC_LEN
    ):
        idx += _step_phonetic(clean, idx, primary=primary, alt=alt)

    return ("".join(primary), "".join(alt))


def compile_fst(
    db_path: Path,
    fst_path: Path,
    *,
    phonetic_fst_path: Path | None = None,
    confusables_in: Path | None = None,
    confusables_fst_path: Path | None = None,
) -> int:
    """Invoke the Rust ``build_lexicon_fst`` binary to compile lexical FST indexes.

    Args:
        db_path: Path to source ``dict.db``.
        fst_path: Destination path for ``lexicon.fst``.
        phonetic_fst_path: Optional destination path for ``phonetic.fst`` (defaults to
            sibling ``phonetic.fst`` next to ``fst_path``).
        confusables_in: Optional path to ``confusables.json`` (e.g.
            ``assets/.cmudict/confusables.json``). When provided and present on disk,
            also compiles ``confusables.fst``.
        confusables_fst_path: Optional destination path for ``confusables.fst``
            (defaults to sibling ``confusables.fst`` next to ``fst_path``).

    Returns:
        Exit code returned by Cargo.
    """
    repo_root = Path(__file__).resolve().parents[2]
    manifest = repo_root / "crates" / "gremlin-app" / "Cargo.toml"
    phon_out = phonetic_fst_path or fst_path.with_name("phonetic.fst")
    cmd = [
        "cargo",
        "run",
        "--release",
        "--manifest-path",
        str(manifest),
        "--bin",
        "build_lexicon_fst",
        "--",
        "--db",
        str(db_path),
        "--out",
        str(fst_path),
        "--phonetic-out",
        str(phon_out),
    ]
    if confusables_in is not None and confusables_in.is_file():
        conf_out = confusables_fst_path or fst_path.with_name("confusables.fst")
        cmd.extend(
            [
                "--confusables-in",
                str(confusables_in),
                "--confusables-out",
                str(conf_out),
            ]
        )
    print(f"Compiling FST: {' '.join(cmd)}")
    return subprocess.run(cmd, cwd=repo_root, timeout=600, check=False).returncode


def _build_parser(repo_root: Path) -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=(
            "Build single-source Kaikki SQLite dictionary (dict.db) and compile "
            "lexicon.fst, phonetic.fst, and optional confusables.fst."
        )
    )
    parser.add_argument("--out-dir", type=Path, default=repo_root / "assets")
    parser.add_argument(
        "--kaikki-path",
        type=Path,
        default=None,
        help="Explicit path to kaikki.org-dictionary-English-words.jsonl(.gz).",
    )
    parser.add_argument(
        "--confusables-in",
        type=Path,
        default=None,
        help=(
            "Explicit path to confusables.json "
            "(default: <out-dir>/.cmudict/confusables.json when present)."
        ),
    )
    parser.add_argument(
        "--min-entries",
        type=int,
        default=MIN_DICT_ENTRIES,
        help=f"Minimum expected dictionary rows (default: {MIN_DICT_ENTRIES}).",
    )
    parser.add_argument(
        "--skip-fst",
        action="store_true",
        help="Build dict.db only without invoking cargo to compile FST indexes.",
    )
    return parser


def main() -> int:
    """Build ``dict.db`` and optionally compile ``lexicon.fst``, ``phonetic.fst``, and ``confusables.fst``.

    Returns:
        Process exit code (0 on success, non-zero on failure).
    """
    repo_root = Path(__file__).resolve().parents[2]
    args = _build_parser(repo_root).parse_args()
    args.out_dir.mkdir(parents=True, exist_ok=True)
    db_path = args.out_dir / "dict.db"
    fst_path = args.out_dir / "lexicon.fst"
    default_confusables = args.out_dir / ".cmudict" / "confusables.json"
    if args.confusables_in is not None:
        if not args.confusables_in.is_file():
            print(
                f"ALERT: Confusables JSON not found: {args.confusables_in}",
                file=sys.stderr,
            )
            return 1
        confusables_in: Path | None = args.confusables_in
    elif default_confusables.is_file():
        confusables_in = default_confusables
    else:
        confusables_in = None

    try:
        kaikki_path = find_local_kaikki(args.out_dir, args.kaikki_path)
    except FileNotFoundError as exc:
        print(f"ALERT: {exc}", file=sys.stderr)
        return 1

    lexicon_rows, entry_rows = parse_kaikki(kaikki_path)
    tmp_db_path = db_path.with_suffix(".db.part")
    total_entries, total_lexicon, too_few = _write_sqlite_db(
        tmp_db_path, lexicon_rows, entry_rows, min_entries=args.min_entries
    )
    if too_few:
        tmp_db_path.unlink(missing_ok=True)
        print(
            f"ALERT: Built dict.db has {total_entries} entries / {total_lexicon} "
            f"lexicon keys (expected >= {args.min_entries})",
            file=sys.stderr,
        )
        return 1

    tmp_db_path.replace(db_path)
    db_mb = db_path.stat().st_size / (1024 * 1024)
    print(
        f"Wrote {db_path} ({total_lexicon:,} lexicon keys, "
        f"{total_entries:,} entries, {db_mb:.1f} MB)"
    )

    if not args.skip_fst:
        rc = compile_fst(db_path, fst_path, confusables_in=confusables_in)
        if rc != 0:
            print(
                f"ALERT: build_lexicon_fst failed with exit code {rc}", file=sys.stderr
            )
            return rc
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
