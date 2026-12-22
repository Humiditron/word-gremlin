#!/usr/bin/env python3
"""Build single-source Kaikki SQLite dictionary (dict.db) and compile lexicon.fst."""

import argparse
import contextlib
import gzip
import json
import os
import re
import sqlite3
import subprocess
import sys
from pathlib import Path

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
VARIANT_FORM_TAGS = {"alternative", "obsolete", "archaic", "pronunciation-spelling", "misspelling"}

EXCLUDED_WORDS = {"grammer"}

MISSPELLING_GLOSS_RE = re.compile(r"^\s*misspelling of\s+([A-Za-z'-]+)", re.IGNORECASE)

CURATED_OVERRIDES = [
    ("definitely", "adverb", "/ˈdɛf.ɪ.nɪt.li/", "def·i·nite·ly", [{"pos": "adverb", "domain": "", "gloss": "Without doubt; certainly.", "example": ""}], {"syn": ["undoubtedly", "surely"], "ant": ["doubtfully"], "related": []}, "", POS_ADV, 1500),
    ("grammar", "noun", "/ˈɡræm.ər/", "gram·mar", [{"pos": "noun", "domain": "", "gloss": "The rules and structure of a language.", "example": ""}], {"syn": ["syntax", "usage"], "ant": [], "related": []}, "", POS_NOUN, 1500),
    ("gremlin", "noun", "/ˈɡrɛm.lɪn/", "grem·lin", [{"pos": "noun", "domain": "", "gloss": "A mischievous sprite blamed for mechanical or text glitches.", "example": ""}], {"syn": ["imp", "sprite"], "ant": [], "related": []}, "", POS_NOUN, 1200),
    ("receive", "verb", "/rɪˈsiːv/", "re·ceive", [{"pos": "verb", "domain": "", "gloss": "To be given, presented with, or paid something.", "example": ""}], {"syn": ["get", "obtain", "accept"], "ant": ["give", "send"], "related": []}, "", POS_VERB, 1500),
    ("separate", "adjective", "/ˈsɛp.ər.ət/", "sep·a·rate", [{"pos": "adjective", "domain": "", "gloss": "Forming or viewed as a unit apart or by itself.", "example": ""}], {"syn": ["distinct", "detached"], "ant": ["joined", "combined"], "related": []}, "", POS_ADJ, 1500),
    ("occurrence", "noun", "/əˈkɜːr.əns/", "oc·cur·rence", [{"pos": "noun", "domain": "", "gloss": "An incident or event that happens.", "example": ""}], {"syn": ["event", "happening", "instance"], "ant": [], "related": []}, "", POS_NOUN, 1200),
    ("accommodation", "noun", "/əˌkɒm.əˈdeɪ.ʃən/", "ac·com·mo·da·tion", [{"pos": "noun", "domain": "", "gloss": "A room, group of rooms, or building in which someone may live or stay.", "example": ""}], {"syn": ["lodging", "housing"], "ant": [], "related": []}, "", POS_NOUN, 1200),
    ("embarrass", "verb", "/ɪmˈbær.əs/", "em·bar·rass", [{"pos": "verb", "domain": "", "gloss": "Cause someone to feel awkward, self-conscious, or ashamed.", "example": ""}], {"syn": ["fluster", "discomfit"], "ant": [], "related": []}, "", POS_VERB, 1200),
    ("necessary", "adjective", "/ˈnɛs.əˌsɛr.i/", "nec·es·sar·y", [{"pos": "adjective", "domain": "", "gloss": "Required to be done, achieved, or present; needed.", "example": ""}], {"syn": ["essential", "required"], "ant": ["unnecessary", "optional"], "related": []}, "", POS_ADJ, 1500),
    ("privilege", "noun", "/ˈprɪv.ə.lɪdʒ/", "priv·i·lege", [{"pos": "noun", "domain": "", "gloss": "A special right, advantage, or immunity granted to a particular person or group.", "example": ""}], {"syn": ["advantage", "entitlement"], "ant": [], "related": []}, "", POS_NOUN, 1200),
    ("conscience", "noun", "/ˈkɒn.ʃəns/", "con·science", [{"pos": "noun", "domain": "", "gloss": "An inner feeling or voice acting as a guide to the rightness or wrongness of one's behavior.", "example": ""}], {"syn": ["morals", "scruples"], "ant": [], "related": []}, "", POS_NOUN, 1200),
    ("threshold", "noun", "/ˈθrɛʃ.oʊld/", "thresh·old", [{"pos": "noun", "domain": "", "gloss": "The magnitude or intensity that must be exceeded for a certain reaction or condition to occur.", "example": ""}], {"syn": ["brink", "limit", "onset"], "ant": [], "related": []}, "", POS_NOUN, 1200),
    ("ubiquitous", "adjective", "/juːˈbɪk.wɪ.təs/", "u·biq·ui·tous", [{"pos": "adjective", "domain": "", "gloss": "Present, appearing, or found everywhere.", "example": ""}], {"syn": ["omnipresent", "pervasive"], "ant": ["rare", "scarce"], "related": []}, "", POS_ADJ, 1200),
    ("deterministic", "adjective", "/dɪˌtɜː.mɪˈnɪs.tɪk/", "de·ter·min·is·tic", [{"pos": "adjective", "domain": "", "gloss": "Relating to the doctrine or behavior that all events are determined by causes external to the will.", "example": ""}], {"syn": ["predictable", "causal"], "ant": ["random", "stochastic"], "related": []}, "", POS_ADJ, 1200),
]


def find_local_kaikki(out_dir: Path, explicit_path: Path | None) -> Path:
    """Locate a local Kaikki English JSONL or JSONL.GZ file."""
    if explicit_path is not None:
        if not explicit_path.is_file():
            raise FileNotFoundError(f"Specified Kaikki dataset not found: {explicit_path}")
        return explicit_path

    repo_root = Path(__file__).resolve().parents[2]
    assets_kaikki = repo_root / "assets" / ".kaikki"
    candidates = [
        assets_kaikki / "kaikki.org-dictionary-English-words.jsonl",
        assets_kaikki / "kaikki.org-dictionary-English-words.jsonl.gz",
        out_dir.parent / "assets" / ".kaikki" / "kaikki.org-dictionary-English-words.jsonl",
        out_dir.parent / "assets" / ".kaikki" / "kaikki.org-dictionary-English-words.jsonl.gz",
        out_dir / ".kaikki" / "kaikki.org-dictionary-English-words.jsonl",
        out_dir / ".kaikki" / "kaikki.org-dictionary-English-words.jsonl.gz",
        out_dir / "cache" / "kaikki.org-dictionary-English-words.jsonl",
        out_dir / "cache" / "kaikki.org-dictionary-English-words.jsonl.gz",
    ]
    for candidate in candidates:
        if candidate.is_file() and candidate.stat().st_size > 0:
            return candidate
    raise FileNotFoundError(
        f"No Kaikki JSONL found in {assets_kaikki} (or {out_dir / '.kaikki'}). "
        "Place kaikki.org-dictionary-English-words.jsonl(.gz) there or pass --kaikki-path."
    )


def open_kaikki_stream(path: Path):
    """Open plain .jsonl or compressed .jsonl.gz as a UTF-8 text stream."""
    if path.suffix == ".gz":
        return gzip.open(path, "rt", encoding="utf-8")
    return path.open("rt", encoding="utf-8")


def extract_sound_signals(entry: dict) -> tuple[str, bool, bool]:
    """Return (best_ipa, has_us_or_rp_ipa, has_audio) from Kaikki sounds."""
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
    """Strip Kaikki's ASCII 'Etymology tree ... ▲ ...' header, keeping prose summary."""
    text = str(raw or "").strip()
    if not text:
        return ""
    if text.startswith("Etymology tree"):
        lines = text.splitlines()
        # Prose typically begins with 'From ...' or after the last '▲' / tree line
        for idx, line in enumerate(lines):
            stripped = line.strip()
            if stripped.startswith(("From ", "Borrowed ", "Inherited ", "Learned ", "Coined ", "Blend ", "Back-formation ", "Calque ", "Clipping ", "Abbreviation ", "Initialism ", "Acronym ", "Onomatopoeic", "By surface analysis")):
                return " ".join(" ".join(lines[idx:]).split())[:500]
        return ""
    return " ".join(text.split())[:500]


def extract_hyphenation(entry: dict) -> str:
    """Extract primary hyphenation string (e.g. 'dic·tion·ar·y') from Kaikki."""
    for h in entry.get("hyphenations") or ():
        if isinstance(h, dict):
            parts = [str(p).strip() for p in (h.get("parts") or ()) if str(p).strip()]
            if len(parts) > 1:
                return "·".join(parts)
    return ""


def extract_domain(sense: dict) -> str:
    """Extract concise domain/topic label from a Kaikki sense."""
    topics = [str(t).strip() for t in (sense.get("topics") or ()) if str(t).strip()]
    if topics:
        return topics[0].title()
    return ""


def extract_example(sense: dict) -> str:
    """Extract first concise modern example sentence from a Kaikki sense."""
    for ex in sense.get("examples") or ():
        if isinstance(ex, dict):
            if ex.get("type") == "quotation":
                continue
            txt = " ".join(str(ex.get("text") or "").split())
            if txt and len(txt) <= 180:
                return txt
    return ""


def parse_kaikki(kaikki_path: Path):
    """Stream Kaikki JSONL once and build hot-path lexicon + cold-path entries."""
    print(f"Streaming Kaikki dataset: {kaikki_path}")

    # Cold-path root lemma accumulator
    # entries_agg[word] = [pos_list, ipa, hyphenation, senses_list, syn_list, ant_list, rel_list, etymology]
    entries_agg: dict[str, list] = {}
    # Hot-path lexicon accumulator
    # lexicon_agg[word] = [lemma, pos_mask, flags, ipa, weight]
    lexicon_agg: dict[str, list] = {}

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

            if entry.get("lang_code") != "en":
                continue

            raw_word = str(entry.get("word") or "").strip()
            word = raw_word.lower()
            if not word or word in EXCLUDED_WORDS or len(word) > 64 or "\n" in word or "\r" in word:
                continue

            pos = str(entry.get("pos") or "entry").strip().lower() or "entry"
            pos_bit = POS_BIT_MAP.get(pos, 0)
            is_proper = pos == "name" or (raw_word[:1].isupper() and pos != "abbrev")

            ipa, has_us_rp_ipa, has_audio = extract_sound_signals(entry)
            hyphenation = extract_hyphenation(entry)
            etymology = strip_etymology_tree(entry.get("etymology_text") or "")

            entry_flags = FLAG_PROPER_NOUN if is_proper else 0
            modern_sense_count = 0
            misspelling_target = ""
            parsed_senses: list[dict] = []
            entry_syns: list[str] = []
            entry_ants: list[str] = []
            entry_rels: list[str] = []

            for syn in entry.get("synonyms") or ():
                if isinstance(syn, dict):
                    sw = str(syn.get("word") or "").strip()
                    if sw and sw not in entry_syns and len(entry_syns) < MAX_THESAURUS_ITEMS:
                        entry_syns.append(sw)
            for ant in entry.get("antonyms") or ():
                if isinstance(ant, dict):
                    aw = str(ant.get("word") or "").strip()
                    if aw and aw not in entry_ants and len(entry_ants) < MAX_THESAURUS_ITEMS:
                        entry_ants.append(aw)
            for rel in entry.get("related") or ():
                if isinstance(rel, dict):
                    rw = str(rel.get("word") or "").strip()
                    if rw and rw not in entry_rels and len(entry_rels) < MAX_THESAURUS_ITEMS:
                        entry_rels.append(rw)

            for sense in entry.get("senses") or ():
                if not isinstance(sense, dict):
                    continue
                tags = {str(t).lower() for t in (sense.get("tags") or ())}
                glosses = [str(g).strip() for g in (sense.get("glosses") or ()) if str(g).strip()]
                if not glosses:
                    continue
                gloss_text = " ".join(" — ".join(glosses).split())

                m_miss = MISSPELLING_GLOSS_RE.match(gloss_text)
                if (tags & MISSPELLING_TAGS) or m_miss:
                    entry_flags |= FLAG_KNOWN_MISSPELLING
                    if not misspelling_target:
                        for key in ("alt_of", "form_of"):
                            refs = sense.get(key) or ()
                            if refs and isinstance(refs[0], dict):
                                t = str(refs[0].get("word") or "").strip().lower()
                                if t:
                                    misspelling_target = t
                                    break
                        if not misspelling_target and m_miss:
                            misspelling_target = m_miss.group(1).lower()
                    continue

                if tags & OBSOLETE_TAGS:
                    entry_flags |= FLAG_OBSOLETE_ARCHAIC
                if tags & RARE_TAGS:
                    entry_flags |= FLAG_RARE
                if tags & SLANG_TAGS:
                    entry_flags |= FLAG_SLANG

                if not (tags & OBSOLETE_TAGS):
                    modern_sense_count += 1

                domain = extract_domain(sense)
                example = extract_example(sense)
                if len(parsed_senses) < MAX_SENSES_PER_WORD:
                    parsed_senses.append({
                        "pos": pos,
                        "domain": domain,
                        "gloss": gloss_text,
                        "example": example,
                    })

                for syn in sense.get("synonyms") or ():
                    if isinstance(syn, dict):
                        sw = str(syn.get("word") or "").strip()
                        if sw and sw not in entry_syns and len(entry_syns) < MAX_THESAURUS_ITEMS:
                            entry_syns.append(sw)
                for ant in sense.get("antonyms") or ():
                    if isinstance(ant, dict):
                        aw = str(ant.get("word") or "").strip()
                        if aw and aw not in entry_ants and len(entry_ants) < MAX_THESAURUS_ITEMS:
                            entry_ants.append(aw)
                for rel in sense.get("related") or ():
                    if isinstance(rel, dict):
                        rw = str(rel.get("word") or "").strip()
                        if rw and rw not in entry_rels and len(entry_rels) < MAX_THESAURUS_ITEMS:
                            entry_rels.append(rw)

            # Compute prominence weight from Kaikki signals
            is_dampened = (
                (entry_flags & (FLAG_KNOWN_MISSPELLING | FLAG_OBSOLETE_ARCHAIC | FLAG_PROPER_NOUN)) != 0
                and modern_sense_count == 0
            ) or is_proper
            if is_dampened:
                weight = 1
            else:
                trans_count = min(len(entry.get("translations") or ()), 300)
                thes_count = len(entry_syns) + len(entry.get("derived") or ())
                weight = (
                    100
                    + min(modern_sense_count * 50, 500)
                    + (150 if has_us_rp_ipa else 0)
                    + (100 if has_audio else 0)
                    + trans_count
                    + min(thes_count * 25, 250)
                )

            # Update hot-path lexicon for headword
            lex = lexicon_agg.get(word)
            if lex is None:
                lexicon_agg[word] = [
                    misspelling_target if (entry_flags & FLAG_KNOWN_MISSPELLING) else "",
                    pos_bit,
                    entry_flags,
                    ipa,
                    weight,
                ]
            else:
                lex[1] |= pos_bit
                if not lex[3] and ipa:
                    lex[3] = ipa
                if weight > lex[4]:
                    lex[4] = weight
                    # If this entry is a clean modern word, clear dampened-only flags
                    if weight > 1:
                        lex[0] = ""
                        lex[2] = (lex[2] | entry_flags) & ~(FLAG_KNOWN_MISSPELLING | FLAG_OBSOLETE_ARCHAIC)
                else:
                    lex[2] |= entry_flags

            # Skip cold-path entry creation for pure misspellings or capitalized proper names
            if parsed_senses and not is_proper and not (entry_flags & FLAG_KNOWN_MISSPELLING):
                erec = entries_agg.get(word)
                if erec is None:
                    entries_agg[word] = [
                        [pos],
                        ipa,
                        hyphenation,
                        parsed_senses[:MAX_SENSES_PER_WORD],
                        entry_syns,
                        entry_ants,
                        entry_rels,
                        etymology,
                    ]
                else:
                    if pos not in erec[0] and len(erec[0]) < MAX_POS_PER_WORD:
                        erec[0].append(pos)
                    if not erec[1] and ipa:
                        erec[1] = ipa
                    if not erec[2] and hyphenation:
                        erec[2] = hyphenation
                    for s in parsed_senses:
                        if len(erec[3]) < MAX_SENSES_PER_WORD:
                            erec[3].append(s)
                    for sw in entry_syns:
                        if sw not in erec[4] and len(erec[4]) < MAX_THESAURUS_ITEMS:
                            erec[4].append(sw)
                    for aw in entry_ants:
                        if aw not in erec[5] and len(erec[5]) < MAX_THESAURUS_ITEMS:
                            erec[5].append(aw)
                    for rw in entry_rels:
                        if rw not in erec[6] and len(erec[6]) < MAX_THESAURUS_ITEMS:
                            erec[6].append(rw)
                    if not erec[7] and etymology:
                        erec[7] = etymology

            # Register valid inflected forms & variant traps in lexicon
            if weight > 1 and not is_proper:
                form_weight = max(1, int(weight * 0.6))
                for form_obj in entry.get("forms") or ():
                    if not isinstance(form_obj, dict):
                        continue
                    fw = str(form_obj.get("form") or "").strip().lower()
                    if not fw or fw == word or fw in EXCLUDED_WORDS or len(fw) > 64 or "\n" in fw or " " in fw:
                        continue
                    ftags = {str(t).lower() for t in (form_obj.get("tags") or ())}
                    if "table-tags" in ftags or "inflection-template" in ftags:
                        continue
                    is_variant_trap = bool(ftags & VARIANT_FORM_TAGS)
                    f_flags = FLAG_KNOWN_MISSPELLING if is_variant_trap else 0
                    f_weight = 1 if is_variant_trap else form_weight

                    existing_form = lexicon_agg.get(fw)
                    if existing_form is None:
                        lexicon_agg[fw] = [word, pos_bit, f_flags, "", f_weight]
                    elif f_weight > existing_form[4]:
                        existing_form[1] |= pos_bit
                        existing_form[4] = f_weight
                        if not is_variant_trap:
                            existing_form[2] &= ~FLAG_KNOWN_MISSPELLING
                            if not existing_form[0]:
                                existing_form[0] = word

    # Materialize SQLite rows
    entry_rows: list[tuple[str, str, str, str, str, str, str]] = []
    for word, (pos_list, ipa, hyph, senses, syn, ant, rel, etym) in entries_agg.items():
        entry_rows.append((
            word,
            ", ".join(pos_list) if pos_list else "entry",
            ipa,
            hyph,
            json.dumps(senses, separators=(",", ":"), ensure_ascii=False),
            json.dumps({"syn": syn, "ant": ant, "related": rel}, separators=(",", ":"), ensure_ascii=False),
            etym,
        ))

    lexicon_rows: list[tuple[str, str, int, int, str, int]] = []
    for word, (lemma, pos_mask, flags, ipa, weight) in lexicon_agg.items():
        lexicon_rows.append((word, lemma, pos_mask, flags, ipa, weight))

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


def compile_fst(db_path: Path, fst_path: Path) -> int:
    """Invoke the Rust build_lexicon_fst binary to compile lexicon.fst from dict.db."""
    repo_root = Path(__file__).resolve().parents[2]
    manifest = repo_root / "src-tauri" / "Cargo.toml"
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
    ]
    print(f"Compiling FST: {' '.join(cmd)}")
    proc = subprocess.run(cmd, cwd=repo_root, check=False)
    return proc.returncode


def main() -> int:
    repo_root = Path(__file__).resolve().parents[2]
    parser = argparse.ArgumentParser(
        description="Build single-source Kaikki SQLite dictionary (dict.db) and compile lexicon.fst."
    )
    parser.add_argument("--out-dir", type=Path, default=repo_root / "assets")
    parser.add_argument(
        "--kaikki-path",
        type=Path,
        default=None,
        help="Explicit path to kaikki.org-dictionary-English-words.jsonl(.gz).",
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
        help="Build dict.db only without invoking cargo to compile lexicon.fst.",
    )
    args = parser.parse_args()

    args.out_dir.mkdir(parents=True, exist_ok=True)
    db_path = args.out_dir / "dict.db"
    fst_path = args.out_dir / "lexicon.fst"

    try:
        kaikki_path = find_local_kaikki(args.out_dir, args.kaikki_path)
    except FileNotFoundError as exc:
        print(f"ALERT: {exc}", file=sys.stderr)
        return 1

    lexicon_rows, entry_rows = parse_kaikki(kaikki_path)

    tmp_db_path = db_path.with_suffix(".db.part")
    if tmp_db_path.exists():
        tmp_db_path.unlink()

    with contextlib.closing(sqlite3.connect(tmp_db_path)) as conn:
        cur = conn.cursor()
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
                etymology TEXT NOT NULL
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

        cur.executemany(
            "INSERT INTO lexicon (word, lemma, pos_mask, flags, ipa, weight) VALUES (?, ?, ?, ?, ?, ?)",
            lexicon_rows,
        )
        cur.executemany(
            "INSERT INTO entries (word, pos, ipa, hyphenation, senses_json, thesaurus_json, etymology) VALUES (?, ?, ?, ?, ?, ?, ?)",
            entry_rows,
        )

        # Overlay curated entries
        curated_entries = [
            (
                w,
                pos,
                ipa,
                hyph,
                json.dumps(senses, separators=(",", ":"), ensure_ascii=False),
                json.dumps(thes, separators=(",", ":"), ensure_ascii=False),
                etym,
            )
            for (w, pos, ipa, hyph, senses, thes, etym, _pm, _wt) in CURATED_OVERRIDES
        ]
        curated_lexicon = [
            (w, "", pos_mask, 0, ipa, weight)
            for (w, _pos, ipa, _hyph, _senses, _thes, _etym, pos_mask, weight) in CURATED_OVERRIDES
        ]
        cur.executemany(
            "INSERT OR REPLACE INTO entries (word, pos, ipa, hyphenation, senses_json, thesaurus_json, etymology) VALUES (?, ?, ?, ?, ?, ?, ?)",
            curated_entries,
        )
        cur.executemany(
            "INSERT OR REPLACE INTO lexicon (word, lemma, pos_mask, flags, ipa, weight) VALUES (?, ?, ?, ?, ?, ?)",
            curated_lexicon,
        )

        conn.commit()
        total_entries = cur.execute("SELECT COUNT(*) FROM entries").fetchone()[0]
        total_lexicon = cur.execute("SELECT COUNT(*) FROM lexicon").fetchone()[0]

        too_few = total_entries < args.min_entries or total_lexicon < args.min_entries
        if not too_few:
            cur.execute("VACUUM;")
            cur.execute("ANALYZE;")

    if too_few:
        tmp_db_path.unlink(missing_ok=True)
        print(
            f"ALERT: Built dict.db has {total_entries} entries / {total_lexicon} lexicon keys (expected >= {args.min_entries})",
            file=sys.stderr,
        )
        return 1

    tmp_db_path.replace(db_path)

    db_mb = db_path.stat().st_size / (1024 * 1024)
    print(f"Wrote {db_path} ({total_lexicon:,} lexicon keys, {total_entries:,} entries, {db_mb:.1f} MB)")

    if not args.skip_fst:
        rc = compile_fst(db_path, fst_path)
        if rc != 0:
            print(f"ALERT: build_lexicon_fst failed with exit code {rc}", file=sys.stderr)
            return rc

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
