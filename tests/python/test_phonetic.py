######################################################
#||                                                ||#
#||  File:       test_phonetic.py                  ||#
#||  Abstract:   Double-Metaphone key unit tests.  ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

"""Unit tests for Double-Metaphone phonetic key generation in build_dict_db."""

__all__: list[str] = []

import importlib.util
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[2]


def _load_build_dict_db() -> Any:
    script_path = REPO_ROOT / "scripts/app_scripts/build_dict_db.py"
    spec = importlib.util.spec_from_file_location("wg_build_dict_db", script_path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Unable to load script module from {script_path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


build_dict_db = _load_build_dict_db()
double_metaphone = build_dict_db.double_metaphone


def _levenshtein(a: str, b: str) -> int:
    if len(a) < len(b):
        a, b = b, a
    prev = list(range(len(b) + 1))
    for i, ch_a in enumerate(a, start=1):
        curr = [i]
        for j, ch_b in enumerate(b, start=1):
            cost = 0 if ch_a == ch_b else 1
            curr.append(min(prev[j] + 1, curr[j - 1] + 1, prev[j - 1] + cost))
        prev = curr
    return prev[-1]


def test_phonetic_exact_key_collisions() -> None:
    """Verify Hooked-on-Phonics misspellings collide with canonical targets."""
    exact_pairs = [
        ("enuff", "enough"),
        ("nolidge", "knowledge"),
        ("fisiks", "physics"),
        ("fantom", "phantom"),
        ("fonetik", "phonetic"),
    ]
    for misspelling, canonical in exact_pairs:
        m_primary, _ = double_metaphone(misspelling)
        c_primary, _ = double_metaphone(canonical)
        assert m_primary == c_primary, (
            f"Expected exact phonetic collision for {misspelling!r} -> {canonical!r}, "
            f"got {m_primary!r} vs {c_primary!r}"
        )


def test_phonetic_alternate_and_near_matches() -> None:
    """Verify silent-digraph alternate keys and bounded fuzzy distance on long words."""
    tho_primary, _ = double_metaphone("tho")
    _, though_alt = double_metaphone("though")
    assert tho_primary == though_alt

    alt_mis, _ = double_metaphone("altunititives")
    alt_can, _ = double_metaphone("alternatives")
    assert _levenshtein(alt_mis, alt_can) <= 2, f"{alt_mis!r} vs {alt_can!r}"

    ban_mis, _ = double_metaphone("banna")
    ban_can, _ = double_metaphone("banana")
    assert _levenshtein(ban_mis, ban_can) <= 1, f"{ban_mis!r} vs {ban_can!r}"
