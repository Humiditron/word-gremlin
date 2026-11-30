#!/usr/bin/env python3
"""Build local SQLite dictionary (dict.db) and SymSpell frequency dictionary offline."""

import argparse
import sqlite3
from pathlib import Path

SEED_ENTRIES = [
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


def load_system_words() -> list[str]:
    words_file = Path("/usr/share/dict/words")
    if not words_file.exists():
        return []
    out: list[str] = []
    for raw in words_file.read_text(encoding="utf-8", errors="ignore").splitlines():
        w = raw.strip().lower()
        if w.isalpha() and 2 <= len(w) <= 24:
            out.append(w)
    return out


def main() -> None:
    parser = argparse.ArgumentParser(description="Build local SQLite dictionary and frequency list.")
    parser.add_argument("--out-dir", type=Path, default=Path.home() / ".word-gremlin")
    args = parser.parse_args()

    args.out_dir.mkdir(parents=True, exist_ok=True)
    db_path = args.out_dir / "dict.db"
    freq_path = args.out_dir / "frequency_dictionary_en.txt"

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

    freq_map: dict[str, int] = {}
    for idx, (word, pos, ipa, definition, synonyms) in enumerate(SEED_ENTRIES):
        cur.execute(
            "INSERT INTO entries (word, pos, ipa, definition, synonyms) VALUES (?, ?, ?, ?, ?)",
            (word, pos, ipa, definition, synonyms),
        )
        freq_map[word] = max(1_000_000, 10_000_000 - idx * 100_000)

    for w in load_system_words():
        freq_map.setdefault(w, 50_000)

    conn.commit()
    conn.close()

    sorted_words = sorted(freq_map.items(), key=lambda item: (-item[1], item[0]))
    freq_lines = [f"{word} {count}\n" for word, count in sorted_words]
    freq_path.write_text("".join(freq_lines), encoding="utf-8")

    print(f"Wrote {db_path} ({len(SEED_ENTRIES)} entries) and {freq_path} ({len(sorted_words)} words)")


if __name__ == "__main__":
    main()
