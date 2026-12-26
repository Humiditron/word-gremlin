#!/usr/bin/env python3
"""Recycle clean retain sentences from seeds_raw.jsonl into balanced Stage 1.5 calibration seeds ($0).

Reads existing 4-field seeds from ``seeds_raw.jsonl`` (preserving all original records) and
synthesizes additional high-value Stage 1.5 calibration items from clean sentences:
1. Targeted homophone / confusion-set swaps (real-word errors + clean controls).
2. Realistic 2-edit phonetic and QWERTY typos on content words (forcing Stage 2 escalation).
"""

__all__ = ["main", "recycle_seeds"]

import argparse
import json
import os
import random
import re
from pathlib import Path

CONFUSION_GROUPS: tuple[tuple[str, ...], ...] = (
    ("their", "there"),
    ("then", "than"),
    ("affect", "effect"),
    ("lose", "loose"),
    ("principal", "principle"),
    ("complement", "compliment"),
    ("weather", "whether"),
    ("form", "from"),
    ("desert", "dessert"),
    ("stationary", "stationery"),
    ("council", "counsel"),
    ("cite", "site", "sight"),
    ("bare", "bear"),
    ("brake", "break"),
    ("coarse", "course"),
    ("fair", "fare"),
    ("heal", "heel"),
    ("hear", "here"),
    ("hole", "whole"),
    ("peace", "piece"),
    ("plain", "plane"),
    ("right", "write"),
    ("role", "roll"),
    ("sail", "sale"),
    ("scene", "seen"),
    ("stair", "stare"),
    ("steal", "steel"),
    ("tail", "tale"),
    ("wait", "weight"),
    ("weak", "week"),
    ("wear", "where"),
    ("passed", "past"),
    ("accept", "except"),
    ("advice", "advise"),
    ("allowed", "aloud"),
    ("altar", "alter"),
    ("board", "bored"),
    ("capital", "capitol"),
    ("ensure", "insure"),
    ("farther", "further"),
    ("fourth", "forth"),
    ("grate", "great"),
    ("lead", "led"),
    ("lessen", "lesson"),
    ("miner", "minor"),
    ("pair", "pear"),
    ("peak", "peek"),
    ("personal", "personnel"),
    ("pour", "pore"),
    ("pray", "prey"),
    ("profit", "prophet"),
    ("quiet", "quite"),
    ("rain", "reign"),
    ("seam", "seem"),
    ("sole", "soul"),
    ("suite", "sweet"),
    ("threw", "through"),
    ("to", "too", "two"),
    ("vain", "vein"),
    ("waist", "waste"),
    ("way", "weigh"),
    ("wood", "would"),
    ("your", "you"),
    ("its", "it"),
)

CONFUSION_MAP: dict[str, tuple[str, ...]] = {}
for _group in CONFUSION_GROUPS:
    for _word in _group:
        CONFUSION_MAP[_word] = tuple(w for w in _group if w != _word)

QWERTY_NEIGHBORS: dict[str, str] = {
    "a": "sqw",
    "b": "vgn",
    "c": "xdfv",
    "d": "sfce",
    "e": "wrsd",
    "f": "dgrt",
    "g": "fhty",
    "h": "gjyu",
    "i": "uokj",
    "j": "hkui",
    "k": "jlio",
    "l": "kop",
    "m": "njk",
    "n": "bmhj",
    "o": "iklp",
    "p": "ol",
    "q": "wa",
    "r": "etdf",
    "s": "awdx",
    "t": "ryfg",
    "u": "yihj",
    "v": "cfgb",
    "w": "qeas",
    "x": "zsdc",
    "y": "tugh",
    "z": "asx",
}

PHONETIC_SWAPS: tuple[tuple[str, str], ...] = (
    ("ph", "f"),
    ("tion", "shun"),
    ("ie", "ei"),
    ("ei", "ie"),
    ("ck", "k"),
    ("qu", "kw"),
    ("ght", "te"),
    ("cc", "c"),
    ("mm", "m"),
    ("ss", "s"),
    ("ll", "l"),
    ("rr", "r"),
    ("tt", "t"),
    ("pp", "p"),
    ("nn", "n"),
    ("ance", "ence"),
    ("ence", "ance"),
    ("able", "ible"),
    ("ible", "able"),
)

WORD_RE = re.compile(r"\b[a-zA-Z]{2,}\b")


def _match_case(template: str, replacement: str) -> str:
    if template.isupper():
        return replacement.upper()
    if template[:1].isupper():
        return replacement[:1].upper() + replacement[1:]
    return replacement


def _corrupt_two_edits(word: str, rng: random.Random) -> str | None:
    """Apply a realistic 2-edit phonetic or QWERTY corruption to a lowercase content word."""
    low = word.lower()
    if len(low) < 5 or not low.isalpha():
        return None

    candidate = low
    # Edit 1: phonetic swap if available, else adjacent transposition or vowel slip
    phonetic_applied = False
    for src, dst in PHONETIC_SWAPS:
        if src in candidate:
            candidate = candidate.replace(src, dst, 1)
            phonetic_applied = True
            break

    if not phonetic_applied:
        # Adjacent transposition in the middle of the word
        pos = rng.randint(1, len(candidate) - 3)
        chars = list(candidate)
        chars[pos], chars[pos + 1] = chars[pos + 1], chars[pos]
        candidate = "".join(chars)

    # Edit 2: QWERTY neighbor substitution or interior char deletion
    if len(candidate) >= 5 and rng.random() < 0.65:
        pos = rng.randint(1, len(candidate) - 2)
        ch = candidate[pos]
        neighbors = QWERTY_NEIGHBORS.get(ch, "")
        if neighbors:
            rep = rng.choice(neighbors)
            candidate = candidate[:pos] + rep + candidate[pos + 1 :]
    elif len(candidate) >= 6:
        pos = rng.randint(1, len(candidate) - 2)
        candidate = candidate[:pos] + candidate[pos + 1 :]

    if candidate == low or len(candidate) < 4:
        return None
    return _match_case(word, candidate)


def _replace_span(sentence: str, match: re.Match[str], replacement: str) -> str:
    return sentence[: match.start()] + replacement + sentence[match.end() :]


def _append_unique(
    rows: list[dict[str, str]],
    seen: set[tuple[str, str, str]],
    row: dict[str, str],
) -> bool:
    key = (row["sentence"], row["original"].lower(), row["gold_word"].lower())
    if key in seen:
        return False
    seen.add(key)
    rows.append(row)
    return True


def _emit_homophone_pair(
    sentence: str,
    matches: list[re.Match[str]],
    rng: random.Random,
) -> tuple[dict[str, str] | None, dict[str, str] | None]:
    homophone_matches = [m for m in matches if m.group(0).lower() in CONFUSION_MAP]
    if not homophone_matches:
        return None, None
    chosen = rng.choice(homophone_matches)
    orig_tok = chosen.group(0)
    alt = _match_case(orig_tok, rng.choice(CONFUSION_MAP[orig_tok.lower()]))
    corrupted = {
        "sentence": _replace_span(sentence, chosen, alt),
        "original": alt,
        "gold_word": orig_tok,
        "expected_auth_tier": "auto_correct",
    }
    control = {
        "sentence": sentence,
        "original": orig_tok,
        "gold_word": orig_tok,
        "expected_auth_tier": "retain",
    }
    return corrupted, control


def _emit_two_edit_typo(
    sentence: str,
    matches: list[re.Match[str]],
    rng: random.Random,
) -> dict[str, str] | None:
    content_matches = [
        m
        for m in matches
        if len(m.group(0)) >= 5 and m.group(0).islower() and m.group(0).isalpha()
    ]
    if not content_matches:
        return None
    chosen = rng.choice(content_matches)
    clean_word = chosen.group(0)
    typo = _corrupt_two_edits(clean_word, rng)
    if typo is None:
        return None
    return {
        "sentence": _replace_span(sentence, chosen, typo),
        "original": typo,
        "gold_word": clean_word,
        "expected_auth_tier": "auto_correct",
    }


def _recycle_clean_row(
    row: dict[str, str],
    *,
    rows: list[dict[str, str]],
    seen: set[tuple[str, str, str]],
    stats: dict[str, int],
    rng: random.Random,
) -> None:
    if str(row["original"]).lower() != str(row["gold_word"]).lower():
        return
    sentence = str(row["sentence"])
    matches = list(WORD_RE.finditer(sentence))
    if not matches:
        return

    corrupted, control = _emit_homophone_pair(sentence, matches, rng)
    if corrupted and _append_unique(rows, seen, corrupted):
        stats["homophone_corrupted"] += 1
    if control and _append_unique(rows, seen, control):
        stats["homophone_controls"] += 1

    typo_row = _emit_two_edit_typo(sentence, matches, rng)
    if typo_row and _append_unique(rows, seen, typo_row):
        stats["two_edit_typos"] += 1


def _write_jsonl_atomic(out_path: Path, rows: list[dict[str, str]]) -> None:
    out_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = out_path.with_name(f"{out_path.name}.tmp.{os.getpid()}")
    with tmp_path.open("w", encoding="utf-8", newline="\n") as fh:
        for row in rows:
            fh.write(json.dumps(row, ensure_ascii=False) + "\n")
    tmp_path.replace(out_path)


def recycle_seeds(
    in_path: Path,
    out_path: Path,
    *,
    seed: int = 42,
) -> dict[str, int]:
    """Read ``in_path`` JSONL, keep all original rows, and append recycled hard seeds."""
    rng = random.Random(seed)
    rows: list[dict[str, str]] = []
    seen: set[tuple[str, str, str]] = set()

    for line in in_path.read_text(encoding="utf-8").splitlines():
        trimmed = line.strip()
        if trimmed:
            _append_unique(rows, seen, json.loads(trimmed))

    stats = {
        "original_rows": len(rows),
        "homophone_corrupted": 0,
        "homophone_controls": 0,
        "two_edit_typos": 0,
    }
    for row in tuple(rows):
        _recycle_clean_row(row, rows=rows, seen=seen, stats=stats, rng=rng)

    _write_jsonl_atomic(out_path, rows)
    stats["total_out"] = len(rows)
    return stats


def main(argv: list[str] | None = None) -> int:
    """CLI entry point for recycling clean seeds into hard Stage 1.5 calibration items."""
    parser = argparse.ArgumentParser(
        description="Recycle clean retain sentences into Stage 1.5 calibration seeds ($0)."
    )
    parser.add_argument(
        "--in",
        dest="in_path",
        type=Path,
        default=Path("calib_model_data/seeds_raw.jsonl"),
        help="Input JSONL seed file.",
    )
    parser.add_argument(
        "--out",
        dest="out_path",
        type=Path,
        default=Path("calib_model_data/seeds_recycled.jsonl"),
        help="Output recycled JSONL seed file.",
    )
    parser.add_argument(
        "--seed",
        type=int,
        default=42,
        help="Deterministic PRNG seed (default: 42).",
    )
    args = parser.parse_args(argv)
    stats = recycle_seeds(args.in_path, args.out_path, seed=args.seed)
    print(
        f"Recycled {stats['original_rows']} -> {stats['total_out']} seeds "
        f"(+{stats['homophone_corrupted']} homophone_corrupted, "
        f"+{stats['homophone_controls']} homophone_controls, "
        f"+{stats['two_edit_typos']} two_edit_typos) -> {args.out_path}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
