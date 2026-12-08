#!/usr/bin/env python3
"""Build local SQLite dictionary (dict.db) and SymSpell frequency dictionary from known-good upstream sources."""

import argparse
import json
import sqlite3
import sys
import urllib.request
from pathlib import Path

WEBSTER_JSON_URL = (
    "https://raw.githubusercontent.com/matthewreagan/WebstersEnglishDictionary/master/dictionary_compact.json"
)
SYMSPELL_FREQ_URL = (
    "https://raw.githubusercontent.com/wolfgarbe/SymSpell/master/SymSpell/frequency_dictionary_en_82_765.txt"
)

MIN_DICT_ENTRIES = 50_000
MIN_FREQ_WORDS = 80_000

CURATED_OVERRIDES = [
    ("definitely", "adverb", "/ˈdɛf.ɪ.nɪt.li/", "Without doubt; certainly.", "undoubtedly, surely"),
    ("grammar", "noun", "/ˈɡræm.ər/", "The rules and structure of a language.", "syntax, usage"),
    ("gremlin", "noun", "/ˈɡrɛm.lɪn/", "A mischievous sprite blamed for mechanical or text glitches.", "imp, sprite"),
    ("receive", "verb", "/rɪˈsiːv/", "To be given, presented with, or paid something.", "get, obtain, accept"),
    ("separate", "adjective", "/ˈsɛp.ər.ət/", "Forming or viewed as a unit apart or by itself.", "distinct, detached"),
    ("occurrence", "noun", "/əˈkɜːr.əns/", "An incident or event that happens.", "event, happening, instance"),
    ("accommodation", "noun", "/əˌkɒm.əˈdeɪ.ʃən/", "A room, group of rooms, or building in which someone may live or stay.", "lodging, housing"),
    ("embarrass", "verb", "/ɪmˈbær.əs/", "Cause someone to feel awkward, self-conscious, or ashamed.", "fluster, discomfit"),
    ("necessary", "adjective", "/ˈnɛs.əˌsɛr.i/", "Required to be done, achieved, or present; needed.", "essential, required"),
    ("privilege", "noun", "/ˈprɪv.ə.lɪdʒ/", "A special right, advantage, or immunity granted to a particular person or group.", "advantage, entitlement"),
    ("conscience", "noun", "/ˈkɒn.ʃəns/", "An inner feeling or voice acting as a guide to the rightness or wrongness of one's behavior.", "morals, scruples"),
    ("threshold", "noun", "/ˈθrɛʃ.oʊld/", "The magnitude or intensity that must be exceeded for a certain reaction or condition to occur.", "brink, limit, onset"),
    ("ubiquitous", "adjective", "/juːˈbɪk.wɪ.təs/", "Present, appearing, or found everywhere.", "omnipresent, pervasive"),
    ("deterministic", "adjective", "/dɪˌtɜː.mɪˈnɪs.tɪk/", "Relating to the doctrine or behavior that all events are determined by causes external to the will.", "predictable, causal"),
]


def fetch_cached(url: str, cache_path: Path, min_bytes: int) -> Path:
    """Download url to cache_path if not already cached and valid, or fail loudly."""
    if not url.startswith(("https://", "http://")):
        raise ValueError(f"Unsupported URL scheme for dataset fetch: {url}")
    cache_path.parent.mkdir(parents=True, exist_ok=True)
    if cache_path.is_file() and cache_path.stat().st_size >= min_bytes:
        print(f"Using cached upstream dataset: {cache_path} ({cache_path.stat().st_size // 1024} KB)")
        return cache_path

    part = cache_path.with_suffix(cache_path.suffix + ".part")
    print(f"Fetching upstream dataset: {url} -> {cache_path}")
    req = urllib.request.Request(url, headers={"User-Agent": "word-gremlin-dict-builder/0.2"})
    with urllib.request.urlopen(req, timeout=120) as resp, part.open("wb") as out:
        while True:
            chunk = resp.read(256 * 1024)
            if not chunk:
                break
            out.write(chunk)

    size = part.stat().st_size
    if size < min_bytes:
        part.unlink(missing_ok=True)
        raise RuntimeError(f"Downloaded {cache_path.name} is unexpectedly small ({size} bytes < {min_bytes})")
    part.replace(cache_path)
    return cache_path


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Build local SQLite dictionary and SymSpell frequency list from upstream datasets."
    )
    parser.add_argument("--out-dir", type=Path, default=Path(".word-gremlin"))
    args = parser.parse_args()

    args.out_dir.mkdir(parents=True, exist_ok=True)
    cache_dir = args.out_dir / "cache"
    db_path = args.out_dir / "dict.db"
    freq_path = args.out_dir / "frequency_dictionary_en.txt"

    try:
        webster_path = fetch_cached(WEBSTER_JSON_URL, cache_dir / "dictionary_compact.json", min_bytes=5_000_000)
        symspell_path = fetch_cached(SYMSPELL_FREQ_URL, cache_dir / "frequency_dictionary_en_82_765.txt", min_bytes=500_000)
    except Exception as exc:
        print(f"ALERT: Failed to fetch upstream dictionary corpus: {exc}", file=sys.stderr)
        return 1

    raw_webster: dict[str, str] = json.loads(webster_path.read_text(encoding="utf-8"))
    freq_lines = [
        line.strip()
        for line in symspell_path.read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]
    if len(freq_lines) < MIN_FREQ_WORDS:
        print(
            f"ALERT: Upstream frequency dictionary has only {len(freq_lines)} words (expected >= {MIN_FREQ_WORDS})",
            file=sys.stderr,
        )
        return 1

    if db_path.exists():
        db_path.unlink()

    conn = sqlite3.connect(db_path)
    cur = conn.cursor()
    cur.execute(
        """
        CREATE TABLE entries (
            word TEXT PRIMARY KEY,
            pos TEXT NOT NULL,
            ipa TEXT NOT NULL,
            definition TEXT NOT NULL,
            synonyms TEXT NOT NULL
        )
        """
    )
    cur.execute(
        """
        CREATE TABLE user_dictionary (
            word TEXT PRIMARY KEY,
            pos TEXT NOT NULL DEFAULT 'custom',
            definition TEXT NOT NULL DEFAULT '',
            added_at TEXT NOT NULL DEFAULT (datetime('now'))
        )
        """
    )

    rows_to_insert: list[tuple[str, str, str, str, str]] = []
    seen: set[str] = set()
    for raw_word, raw_def in raw_webster.items():
        w = raw_word.strip().lower()
        d = " ".join(str(raw_def).split())
        if not w or not d or w in seen:
            continue
        seen.add(w)
        rows_to_insert.append((w, "entry", "", d, ""))

    cur.executemany(
        "INSERT INTO entries (word, pos, ipa, definition, synonyms) VALUES (?, ?, ?, ?, ?)",
        rows_to_insert,
    )

    # Overlay curated entries with POS, IPA, and synonyms
    cur.executemany(
        "INSERT OR REPLACE INTO entries (word, pos, ipa, definition, synonyms) VALUES (?, ?, ?, ?, ?)",
        CURATED_OVERRIDES,
    )

    conn.commit()
    total_entries = cur.execute("SELECT COUNT(*) FROM entries").fetchone()[0]
    conn.close()

    if total_entries < MIN_DICT_ENTRIES:
        print(
            f"ALERT: Built dict.db has only {total_entries} entries (expected >= {MIN_DICT_ENTRIES})",
            file=sys.stderr,
        )
        return 1

    freq_path.write_text("\n".join(freq_lines) + "\n", encoding="utf-8")
    print(f"Wrote {db_path} ({total_entries} entries) and {freq_path} ({len(freq_lines)} words)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
