#!/usr/bin/env python3
"""Batch-generate 4-field Stage 1.5 calibration seed JSONL via Gemini 3.5 Flash-Lite Batch API."""

__all__ = [
    "BatchSpec",
    "ChunkPlan",
    "SeedConfig",
    "atomic_write_jsonl",
    "build_chunk_plans",
    "load_dotenv_key",
    "load_seed_config",
    "main",
    "validate_batch_output",
    "write_batch_input_jsonl",
]

import argparse
import json
import math
import re
import sys
import time
from collections import Counter
from dataclasses import dataclass
from os import fsync, getpid, replace
from pathlib import Path
from typing import Any

CALIB_DIR = Path(__file__).resolve().parent
DEFAULT_CONFIG_PATH = CALIB_DIR / "gen_seed.json"
DEFAULT_OUT_PATH = CALIB_DIR / "seeds_raw.jsonl"
DEFAULT_ENV_PATH = CALIB_DIR / ".env"

FILE_MAX_BYTES = 2 * 1024 * 1024 * 1024  # 2 GiB File API limit
BATCH_INPUT_USD_PER_M = 0.15
BATCH_OUTPUT_USD_PER_M = 1.25
AVG_PROMPT_TOKENS_PER_CALL = 300
AVG_OUTPUT_TOKENS_PER_ROW = 40

VALID_TIERS = frozenset({"auto_correct", "suggest", "retain"})
VALID_THINKING_LEVELS = frozenset({"MINIMAL", "LOW", "MEDIUM", "HIGH"})
TERMINAL_STATES = frozenset(
    {
        "JOB_STATE_SUCCEEDED",
        "JOB_STATE_FAILED",
        "JOB_STATE_CANCELLED",
        "JOB_STATE_EXPIRED",
    }
)

# Strict JSON array schema enforced at decode time (SPEC-WG-EVAL-001).
# Generate original/gold_word/expected_auth_tier BEFORE sentence so the model
# commits to the exact target token before writing the sentence containing it.
RESPONSE_SCHEMA: dict[str, Any] = {
    "type": "ARRAY",
    "items": {
        "type": "OBJECT",
        "properties": {
            "original": {"type": "STRING"},
            "gold_word": {"type": "STRING"},
            "expected_auth_tier": {
                "type": "STRING",
                "enum": ["auto_correct", "suggest", "retain"],
            },
            "sentence": {"type": "STRING"},
        },
        "propertyOrdering": ["original", "gold_word", "expected_auth_tier", "sentence"],
        "required": ["original", "gold_word", "expected_auth_tier", "sentence"],
    },
}

SHARD_DOMAINS: tuple[str, ...] = (
    "software engineering and DevOps",
    "hardware design and electronics",
    "workplace email and project management",
    "finance, invoices, and budgeting",
    "cooking, recipes, and dining",
    "travel, logistics, and transit",
    "science, research, and lab notes",
    "education, essays, and tutoring",
    "health, fitness, and daily routines",
    "customer support and product reviews",
    "music, film, and creative writing",
    "home improvement, gardening, and hobbies",
)


@dataclass(frozen=True, slots=True)
class BatchSpec:
    """Single stratum batch definition loaded from ``gen_seed.json``."""

    name: str
    target_gate_reason: str
    target_count: int
    keep_original_ratio: float
    prompt: str


@dataclass(frozen=True, slots=True)
class SeedConfig:
    """Top-level batch generation configuration loaded from ``gen_seed.json``."""

    model: str
    max_items_per_request: int
    oversample_factor: float
    thinking_level: str
    poll_interval_s: int
    system_instruction: str
    batches: tuple[BatchSpec, ...]
    max_wait_s: int = 7200


@dataclass(frozen=True, slots=True)
class ChunkPlan:
    """One 50-row Batch API JSONL request envelope."""

    key: str
    batch_name: str
    chunk_index: int
    row_count: int
    keep_original_ratio: float
    prompt: str


def load_dotenv_key(env_path: Path, key_name: str = "GEMINI_API_KEY") -> str:
    """Read a single key strictly from a local ``.env`` file (never ``os.environ``).

    Args:
        env_path: Path to the ``.env`` file inside ``calib_model_data/``.
        key_name: Exact variable name to extract.

    Returns:
        Stripped value string, or an empty string if the file or key is absent.
    """
    if not env_path.is_file():
        return ""
    for raw_line in env_path.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("export "):
            line = line[len("export ") :].strip()
        if "=" not in line:
            continue
        k, v = line.split("=", 1)
        if k.strip() != key_name:
            continue
        val = v.strip()
        if len(val) >= 2 and val[0] == val[-1] and val[0] in {'"', "'"}:
            val = val[1:-1].strip()
        return val
    return ""


def load_seed_config(path: Path) -> SeedConfig:
    """Parse and validate a ``gen_seed.json`` manifest.

    Args:
        path: Path to the JSON manifest file.

    Returns:
        Validated ``SeedConfig`` instance.

    Raises:
        TypeError: If the root JSON value is not an object.
        ValueError: If required fields are missing or out of bounds.
    """
    raw = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(raw, dict):
        raise TypeError("gen_seed.json root must be a JSON object.")

    batches_raw = raw.get("batches", [])
    if not isinstance(batches_raw, list) or not batches_raw:
        raise ValueError("gen_seed.json must define a non-empty 'batches' list.")

    batches = tuple(
        BatchSpec(
            name=str(item["name"]),
            target_gate_reason=str(item["target_gate_reason"]),
            target_count=max(1, int(item["target_count"])),
            keep_original_ratio=float(item.get("keep_original_ratio", 0.2)),
            prompt=str(item["prompt"]),
        )
        for item in batches_raw
    )
    thinking_level = str(raw.get("thinking_level", "MINIMAL")).strip().upper()
    if thinking_level not in VALID_THINKING_LEVELS:
        raise ValueError(
            f"Invalid thinking_level {thinking_level!r}; expected one of {sorted(VALID_THINKING_LEVELS)}."
        )
    return SeedConfig(
        model=str(raw.get("model", "gemini-3.5-flash-lite")),
        max_items_per_request=max(1, int(raw.get("max_items_per_request", 50))),
        oversample_factor=max(1.0, float(raw.get("oversample_factor", 1.12))),
        thinking_level=thinking_level,
        poll_interval_s=max(10, int(raw.get("poll_interval_s", 60))),
        system_instruction=str(raw["system_instruction"]),
        batches=batches,
    )


def build_chunk_plans(cfg: SeedConfig, scale: float) -> list[ChunkPlan]:
    """Expand stratum batch specs into oversampled 50-row Batch API chunk plans.

    Args:
        cfg: Loaded ``SeedConfig`` manifest.
        scale: Multiplier applied to each stratum's ``target_count``.

    Returns:
        Ordered list of ``ChunkPlan`` entries ready for JSONL serialization.
    """
    plans: list[ChunkPlan] = []
    global_idx = 0
    for batch in cfg.batches:
        remaining = max(
            1, math.ceil(batch.target_count * scale * cfg.oversample_factor)
        )
        chunk_idx = 0
        while remaining > 0:
            chunk_n = min(remaining, cfg.max_items_per_request)
            chunk_idx += 1
            global_idx += 1
            plans.append(
                ChunkPlan(
                    key=f"wg_calib_{global_idx:03d}_{batch.name}_{chunk_idx:02d}",
                    batch_name=batch.name,
                    chunk_index=chunk_idx,
                    row_count=chunk_n,
                    keep_original_ratio=batch.keep_original_ratio,
                    prompt=batch.prompt,
                )
            )
            remaining -= chunk_n
    return plans


def write_batch_input_jsonl(
    cfg: SeedConfig,
    plans: list[ChunkPlan],
    input_path: Path,
) -> int:
    """Serialize Batch API ``GenerateContentRequest`` envelopes to UTF-8 JSONL.

    Args:
        cfg: Loaded ``SeedConfig`` manifest.
        plans: Chunk plans produced by ``build_chunk_plans``.
        input_path: Destination path for ``batch_input.jsonl``.

    Returns:
        Written file size in bytes.

    Raises:
        ValueError: If the output file is empty or exceeds ``FILE_MAX_BYTES``.
    """
    input_path.parent.mkdir(parents=True, exist_ok=True)
    with input_path.open("w", encoding="utf-8", newline="\n") as fh:
        for shard_idx, plan in enumerate(plans):
            retain_n = round(plan.row_count * plan.keep_original_ratio)
            error_n = max(0, plan.row_count - retain_n)
            domain = SHARD_DOMAINS[shard_idx % len(SHARD_DOMAINS)]
            user_text = (
                f"{plan.prompt}\n\n"
                f"Batch shard key: {plan.key}. Domain focus: {domain}. "
                f"Produce exactly {plan.row_count} distinct JSON objects in a single JSON array: "
                f"exactly {error_n} error rows (`auto_correct` or `suggest` where `original != gold_word`) "
                f"and exactly {retain_n} clean `retain` rows (`gold_word == original`). "
                "In EVERY object, `original` MUST appear verbatim inside `sentence`. "
                "Return ONLY the JSON array matching the schema."
            )
            # gemini-3.5-flash-lite rules:
            # - Final turn MUST be role="user".
            # - Do NOT set temperature, topP, topK, frequencyPenalty, or presencePenalty.
            # - Use thinkingLevel (MINIMAL/LOW/MEDIUM/HIGH); thinkingBudget=0 returns HTTP 400 on 3.5 Flash-Lite.
            envelope = {
                "key": plan.key,
                "request": {
                    "systemInstruction": {
                        "parts": [{"text": cfg.system_instruction}],
                    },
                    "contents": [
                        {
                            "role": "user",
                            "parts": [{"text": user_text}],
                        }
                    ],
                    "generationConfig": {
                        "responseMimeType": "application/json",
                        "responseSchema": RESPONSE_SCHEMA,
                        "thinkingConfig": {"thinkingLevel": cfg.thinking_level},
                    },
                },
            }
            fh.write(json.dumps(envelope, ensure_ascii=False) + "\n")

    size_bytes = input_path.stat().st_size
    if size_bytes == 0 or size_bytes > FILE_MAX_BYTES:
        raise ValueError(f"Batch input JSONL size out of bounds: {size_bytes} bytes")
    return size_bytes


def _rejection_reason(
    *,
    sentence: str,
    original: str,
    gold_word: str,
    tier: str,
) -> str | None:
    if not (sentence and original and gold_word) or tier not in VALID_TIERS:
        return "schema_violation"
    if original not in sentence:
        return "original_not_in_sentence"
    if tier == "retain" and gold_word != original:
        return "retain_gold_mismatch"
    if tier != "retain" and gold_word == original:
        return "original_equals_gold"
    return None


def _match_case(template: str, replacement: str) -> str:
    if template.isupper():
        return replacement.upper()
    if template[:1].isupper():
        return replacement[:1].upper() + replacement[1:]
    return replacement


def _repair_original_in_sentence(
    *,
    sentence: str,
    original: str,
    gold_word: str,
    tier: str,
) -> tuple[str, str]:
    if not (sentence and original) or original in sentence:
        return sentence, original
    # Case-insensitive exact match -> adopt exact casing from sentence
    ci_match = re.search(rf"\b{re.escape(original)}\b", sentence, flags=re.IGNORECASE)
    if ci_match is not None:
        return sentence, ci_match.group(0)
    # Error row where model accidentally typed gold_word into sentence -> splice original in
    if tier != "retain" and gold_word and gold_word.casefold() != original.casefold():
        gold_match = re.search(
            rf"\b{re.escape(gold_word)}\b", sentence, flags=re.IGNORECASE
        )
        if gold_match is not None:
            repaired_orig = _match_case(gold_match.group(0), original)
            repaired_sent = (
                sentence[: gold_match.start()]
                + repaired_orig
                + sentence[gold_match.end() :]
            )
            return repaired_sent, repaired_orig
    return sentence, original


def _validate_single_row(
    raw: object,
    key: str,
    seen: set[tuple[str, str]],
) -> tuple[dict[str, str] | None, dict[str, Any] | None]:
    if not isinstance(raw, dict):
        return None, {"key": key, "reason": "row_not_object", "row": raw}

    sentence = str(raw.get("sentence", "")).strip()
    original = str(raw.get("original", "")).strip()
    gold_word = str(raw.get("gold_word", "")).strip()
    tier = str(raw.get("expected_auth_tier", "")).strip().lower()
    if tier == "ignore":
        tier = "retain"

    sentence, original = _repair_original_in_sentence(
        sentence=sentence, original=original, gold_word=gold_word, tier=tier
    )

    reason = _rejection_reason(
        sentence=sentence,
        original=original,
        gold_word=gold_word,
        tier=tier,
    )
    if reason is not None:
        return None, {"key": key, "reason": reason, "row": raw}

    dedupe_key = (sentence.casefold(), original.casefold())
    if dedupe_key in seen:
        return None, {"key": key, "reason": "duplicate_record", "row": raw}
    seen.add(dedupe_key)

    return {
        "sentence": sentence,
        "original": original,
        "gold_word": gold_word,
        "expected_auth_tier": tier,
    }, None


def _extract_batch_rows(raw_line: str, line_no: int) -> tuple[str, list[object]]:
    outer = json.loads(raw_line)
    key = str(outer.get("key", f"line_{line_no}"))
    text_payload = outer["response"]["candidates"][0]["content"]["parts"][0]["text"]
    rows = json.loads(text_payload)
    if not isinstance(rows, list):
        raise TypeError("Inner payload is not a JSON array.")
    return key, rows


def validate_batch_output(
    raw_jsonl_text: str,
) -> tuple[list[dict[str, str]], list[dict[str, Any]], Counter[str]]:
    """Parse Batch API output JSONL, enforce schema/sanity gates, and deduplicate.

    Args:
        raw_jsonl_text: UTF-8 text downloaded from the completed Batch output file.

    Returns:
        Tuple of ``(accepted_rows, rejected_rows, tier_counts)``.
    """
    accepted: list[dict[str, str]] = []
    rejected: list[dict[str, Any]] = []
    seen: set[tuple[str, str]] = set()
    tier_counts: Counter[str] = Counter()

    for line_no, raw_line in enumerate(raw_jsonl_text.splitlines(), start=1):
        if not raw_line.strip():
            continue
        try:
            key, rows = _extract_batch_rows(raw_line, line_no)
        except (KeyError, IndexError, TypeError, ValueError) as exc:
            rejected.append({"line": line_no, "reason": f"parse_error: {exc}"})
            continue

        for item in rows:
            clean, err = _validate_single_row(item, key, seen)
            if err is not None:
                rejected.append(err)
            elif clean is not None:
                accepted.append(clean)
                tier_counts[clean["expected_auth_tier"]] += 1

    return accepted, rejected, tier_counts


def atomic_write_jsonl(target_path: Path, rows: list[dict[str, Any]]) -> None:
    """Crash-safe Windows UTF-8 write via sibling temp file + ``os.replace()``.

    Args:
        target_path: Final output JSONL path.
        rows: Serializable dictionary records to write one per line.
    """
    target_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = target_path.with_name(f"{target_path.name}.tmp.{getpid()}")
    try:
        with tmp_path.open("w", encoding="utf-8", newline="\n") as fh:
            for item in rows:
                fh.write(json.dumps(item, ensure_ascii=False) + "\n")
            fh.flush()
            fsync(fh.fileno())
        replace(tmp_path, target_path)
    except Exception:
        if tmp_path.exists():
            tmp_path.unlink(missing_ok=True)
        raise


def _submit_and_poll_batch(
    *,
    api_key: str,
    cfg: SeedConfig,
    input_jsonl: Path,
    display_name: str,
) -> str:
    from google import genai
    from google.genai import types

    client = genai.Client(api_key=api_key)
    print(f"==> Uploading {input_jsonl.name} via File API (mime_type='jsonl')...")
    uploaded = client.files.upload(
        file=str(input_jsonl),
        config=types.UploadFileConfig(display_name=display_name, mime_type="jsonl"),
    )
    if not uploaded.name:
        raise RuntimeError("File API upload returned an empty file handle.")
    print(f"    Uploaded handle: {uploaded.name}")

    print(
        f"==> Submitting Batch API job on {cfg.model} "
        f"(thinkingLevel={cfg.thinking_level}, 50% off batch rates)..."
    )
    batch_job = client.batches.create(
        model=cfg.model,
        src=uploaded.name,
        config={"display_name": display_name},
    )
    if not batch_job.name:
        raise RuntimeError("Batch API create returned an empty job name.")
    print(f"    Batch job name:  {batch_job.name}")

    t_start = time.monotonic()
    max_polls = max(1, (cfg.max_wait_s // max(cfg.poll_interval_s, 1)) + 1)
    for poll_num in range(1, max_polls + 1):
        current = client.batches.get(name=batch_job.name)
        state_name = current.state.name if current.state else "JOB_STATE_UNSPECIFIED"
        elapsed_s = int(time.monotonic() - t_start)
        mins, secs = divmod(elapsed_s, 60)
        print(f"    [poll #{poll_num:03d} | {mins:02d}m{secs:02d}s] state={state_name}")

        if state_name in TERMINAL_STATES:
            if state_name != "JOB_STATE_SUCCEEDED":
                raise RuntimeError(
                    f"Batch job halted in state {state_name}: {current.error}"
                )
            if not current.dest or not current.dest.file_name:
                raise RuntimeError(
                    "Batch job succeeded without a destination file handle."
                )
            print(f"==> Downloading batch output: {current.dest.file_name}")
            raw_bytes = client.files.download(file=current.dest.file_name)
            return raw_bytes.decode("utf-8")

        if elapsed_s >= cfg.max_wait_s:
            break
        time.sleep(cfg.poll_interval_s)

    raise TimeoutError(
        f"Batch job {batch_job.name} did not reach a terminal state within "
        f"{cfg.max_wait_s}s ({max_polls} polls)."
    )


def _print_plan_summary(cfg: SeedConfig, plans: list[ChunkPlan]) -> None:
    total_rows = sum(p.row_count for p in plans)
    est_in = len(plans) * AVG_PROMPT_TOKENS_PER_CALL
    est_out = total_rows * AVG_OUTPUT_TOKENS_PER_ROW
    est_usd = (est_in / 1_000_000) * BATCH_INPUT_USD_PER_M + (
        est_out / 1_000_000
    ) * BATCH_OUTPUT_USD_PER_M
    print(
        f"Plan: model={cfg.model}, calls={len(plans)}, target_rows={total_rows}, "
        f"thinkingLevel={cfg.thinking_level}, poll={cfg.poll_interval_s}s"
    )
    print(
        f"Est. Batch API footprint: ~{est_in:,} in tok + ~{est_out:,} out tok "
        f"-> ~${est_usd:.3f} USD"
    )


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Batch-generate 4-field Stage 1.5 seed JSONL via Gemini 3.5 Flash-Lite Batch API."
    )
    parser.add_argument(
        "--config",
        type=Path,
        default=DEFAULT_CONFIG_PATH,
        help="Path to gen_seed.json manifest.",
    )
    parser.add_argument(
        "--env-file",
        type=Path,
        default=DEFAULT_ENV_PATH,
        help="Path to local .env file containing GEMINI_API_KEY (never reads os.environ).",
    )
    parser.add_argument(
        "--out",
        type=Path,
        default=DEFAULT_OUT_PATH,
        help="Output 4-field seed JSONL path.",
    )
    parser.add_argument(
        "--scale",
        type=float,
        default=1.0,
        help="Multiplier for batch target counts (1.0 = 1k rows / 20 calls, 6.0 = 6k rows / 120 calls).",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Write/inspect planned Batch API chunks without uploading or calling the API.",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    """CLI entry point for Gemini 3.5 Flash-Lite File-API Batch seed generation.

    Args:
        argv: Optional CLI argument list.

    Returns:
        Exit code (0 on success, 1 on failure).
    """
    args = _build_parser().parse_args(argv)
    cfg = load_seed_config(args.config.resolve())
    plans = build_chunk_plans(cfg, args.scale)
    _print_plan_summary(cfg, plans)

    if args.dry_run:
        for plan in plans:
            print(f"  [dry-run] {plan.key}: rows={plan.row_count}")
        return 0

    env_path = args.env_file.resolve()
    api_key = load_dotenv_key(env_path, "GEMINI_API_KEY")
    if not api_key:
        print(
            f"ALERT: GEMINI_API_KEY not found in {env_path}. "
            "Create calib_model_data/.env with GEMINI_API_KEY=...; "
            "shell environment variables are intentionally ignored.",
            file=sys.stderr,
        )
        return 1

    out_path = args.out.resolve()
    input_jsonl = out_path.with_name("batch_input.jsonl")
    rejects_path = out_path.with_suffix(".rejects.jsonl")

    size_bytes = write_batch_input_jsonl(cfg, plans, input_jsonl)
    print(
        f"==> Wrote {len(plans)} Batch envelopes ({size_bytes:,} bytes) -> {input_jsonl}"
    )

    display_name = f"wg-calib-{sum(p.row_count for p in plans)}"
    raw_output_text = _submit_and_poll_batch(
        api_key=api_key,
        cfg=cfg,
        input_jsonl=input_jsonl,
        display_name=display_name,
    )
    accepted, rejected, tier_counts = validate_batch_output(raw_output_text)

    atomic_write_jsonl(out_path, accepted)
    if rejected:
        atomic_write_jsonl(rejects_path, rejected)

    print(
        f"==> Committed {len(accepted)} valid seeds -> {out_path} "
        f"| Rejected: {len(rejected)} | Tiers: {dict(tier_counts)}"
    )
    if rejected:
        print(f"    Quarantined rejects written -> {rejects_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
