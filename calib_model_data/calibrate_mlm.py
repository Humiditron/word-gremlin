#!/usr/bin/env python3
"""Fit DistilBERT MLM temperature (MLM_TEMP_CHOICE) and Stage 4 FusionParams from scored calibration JSONL."""

__all__ = [
    "FusionConfig",
    "ScoredRecord",
    "calibrate_temperature",
    "evaluate_fusion",
    "load_scored_jsonl",
    "main",
    "sweep_fusion_params",
]

import argparse
import itertools
import json
import math
from dataclasses import dataclass
from pathlib import Path

import numpy as np
from scipy.optimize import minimize_scalar

KEEP_ORIGINAL_OPTION_ID = "keep_original"
KEEP_ORIG_OOV_STAT = -1.25


@dataclass(frozen=True, slots=True)
class ScoredRecord:
    """Single Stage 1.5 calibration item with cached DistilBERT MLM raw log-probs."""

    record_id: str
    split: str
    gate_reason: str
    is_oov_spelling: bool
    option_ids: tuple[str, ...]
    stat_scores: np.ndarray
    raw_logits: np.ndarray
    gold_index: int
    gold_is_keep: bool


@dataclass(frozen=True, slots=True)
class FusionConfig:
    """Stage 4 log-space fusion hyperparameters matching ``decision.rs::FusionParams``."""

    alpha: float
    beta: float
    gamma_oov: float
    gamma_in_vocab: float
    tau_auto: float
    tau_suggest: float


@dataclass(frozen=True, slots=True)
class EvalMetrics:
    """Summary accuracy, calibration, and safety metrics on a scored split."""

    count: int
    raw_mlm_top1: float
    top1_acc: float
    auto_precision: float
    auto_coverage: float
    keep_fpr: float
    ece: float
    nll: float


def _softmax(logits: np.ndarray, temperature: float) -> np.ndarray:
    scaled = logits / max(temperature, 1e-4)
    shifted = scaled - np.max(scaled)
    exps = np.exp(shifted)
    return exps / np.maximum(np.sum(exps), 1e-12)


def _parse_scored_row(row: dict[str, object]) -> ScoredRecord | None:
    raw_logits_list = row.get("raw_logits")
    option_ids_list = row.get("option_ids")
    if not isinstance(raw_logits_list, list) or not isinstance(option_ids_list, list):
        return None
    if len(raw_logits_list) != len(option_ids_list) or len(raw_logits_list) < 2:
        return None

    option_ids = tuple(str(x) for x in option_ids_list)
    gold_id = str(row["gold_option_id"])
    if gold_id not in option_ids:
        return None

    is_oov_spelling = row.get("category") == "spelling" and bool(row.get("is_oov"))
    cands = row.get("candidates", [])
    cand_list = cands if isinstance(cands, list) else []
    stat_by_id = {
        f"alt_{i}": float(c["stat_score"])
        for i, c in enumerate(cand_list)
        if isinstance(c, dict)
    }
    best_stat = (
        float(cand_list[0]["stat_score"])
        if cand_list and isinstance(cand_list[0], dict)
        else 0.0
    )
    keep_stat = KEEP_ORIG_OOV_STAT if is_oov_spelling else 0.0
    centered_stats = [
        keep_stat
        if oid == KEEP_ORIGINAL_OPTION_ID
        else stat_by_id.get(oid, best_stat) - best_stat
        for oid in option_ids
    ]
    return ScoredRecord(
        record_id=str(row["id"]),
        split=str(row.get("split", "train")),
        gate_reason=str(row.get("gate_reason", "")),
        is_oov_spelling=is_oov_spelling,
        option_ids=option_ids,
        stat_scores=np.asarray(centered_stats, dtype=np.float64),
        raw_logits=np.asarray(raw_logits_list, dtype=np.float64),
        gold_index=option_ids.index(gold_id),
        gold_is_keep=(gold_id == KEEP_ORIGINAL_OPTION_ID),
    )


def load_scored_jsonl(path: Path) -> list[ScoredRecord]:
    """Load scored ``SPEC-WG-CALIB-001`` JSONL records containing ``raw_logits``.

    Args:
        path: Path to a scored JSONL file.

    Returns:
        List of ``ScoredRecord`` objects ready for temperature and fusion fitting.
    """
    records: list[ScoredRecord] = []
    for line in path.read_text(encoding="utf-8").splitlines():
        trimmed = line.strip()
        if not trimmed:
            continue
        parsed = _parse_scored_row(json.loads(trimmed))
        if parsed is not None:
            records.append(parsed)
    return records


def _compute_nll_and_ece(
    records: list[ScoredRecord], temperature: float, bins: int = 10
) -> tuple[float, float]:
    if not records:
        return 0.0, 0.0
    nll_sum = 0.0
    confs = np.empty(len(records), dtype=np.float64)
    correct = np.empty(len(records), dtype=np.float64)

    for idx, rec in enumerate(records):
        probs = _softmax(rec.raw_logits, temperature)
        p_gold = float(np.clip(probs[rec.gold_index], 1e-9, 1.0))
        nll_sum -= math.log(p_gold)
        pred = int(np.argmax(probs))
        confs[idx] = float(probs[pred])
        correct[idx] = 1.0 if pred == rec.gold_index else 0.0

    ece = 0.0
    edges = np.linspace(0.0, 1.0, bins + 1)
    for lo, hi in itertools.pairwise(edges):
        mask = (confs >= lo) & (confs <= hi if hi == 1.0 else confs < hi)
        if np.any(mask):
            weight = float(np.mean(mask))
            ece += weight * abs(
                float(np.mean(correct[mask])) - float(np.mean(confs[mask]))
            )

    return nll_sum / len(records), ece


def calibrate_temperature(train_records: list[ScoredRecord]) -> float:
    """Fit scalar softmax temperature ``MLM_TEMP_CHOICE`` minimizing NLL on ``train_records``.

    Args:
        train_records: Scored training split records.

    Returns:
        Optimal scalar temperature in ``[0.25, 8.0]``.
    """
    result = minimize_scalar(
        lambda t: _compute_nll_and_ece(train_records, float(t))[0],
        bounds=(0.25, 8.0),
        method="bounded",
    )
    return float(result.x)


def _score_fusion_record(
    rec: ScoredRecord, temperature: float, cfg: FusionConfig
) -> tuple[bool, bool, bool]:
    """Return ``(top1_hit, is_auto_apply, auto_hit)`` for one scored record."""
    p_ai = np.clip(_softmax(rec.raw_logits, temperature), 1e-6, 1.0)
    gamma = cfg.gamma_oov if rec.is_oov_spelling else cfg.gamma_in_vocab
    penalties = np.asarray(
        [0.0 if oid == KEEP_ORIGINAL_OPTION_ID else gamma for oid in rec.option_ids],
        dtype=np.float64,
    )
    fused = cfg.alpha * rec.stat_scores + cfg.beta * np.log(p_ai) - penalties
    probs = _softmax(fused, 1.0)
    pred = int(np.argmax(probs))
    pred_is_keep = rec.option_ids[pred] == KEEP_ORIGINAL_OPTION_ID
    top1_hit = pred == rec.gold_index
    is_auto = (not pred_is_keep) and float(probs[pred]) >= cfg.tau_auto
    return top1_hit, is_auto, is_auto and top1_hit


def evaluate_fusion(
    records: list[ScoredRecord],
    temperature: float,
    cfg: FusionConfig,
) -> EvalMetrics:
    """Evaluate Stage 4 log-space fusion accuracy, coverage, and keep-original FPR.

    Args:
        records: Scored split records.
        temperature: Calibrated Stage 3 softmax temperature.
        cfg: Candidate ``FusionConfig`` hyperparameters.

    Returns:
        Aggregated ``EvalMetrics``.
    """
    if not records:
        return EvalMetrics(0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0)

    nll, ece = _compute_nll_and_ece(records, temperature)
    raw_mlm_hits = 0
    top1_hits = 0
    auto_total = 0
    auto_hits = 0
    keep_total = 0
    keep_false_auto = 0

    for rec in records:
        raw_mlm_hits += int(int(np.argmax(rec.raw_logits)) == rec.gold_index)
        top1_hit, is_auto, auto_hit = _score_fusion_record(rec, temperature, cfg)
        top1_hits += int(top1_hit)
        auto_total += int(is_auto)
        auto_hits += int(auto_hit)
        keep_total += int(rec.gold_is_keep)
        keep_false_auto += int(rec.gold_is_keep and is_auto)

    return EvalMetrics(
        count=len(records),
        raw_mlm_top1=raw_mlm_hits / len(records),
        top1_acc=top1_hits / len(records),
        auto_precision=(auto_hits / auto_total) if auto_total else 1.0,
        auto_coverage=auto_total / len(records),
        keep_fpr=(keep_false_auto / keep_total) if keep_total else 0.0,
        ece=ece,
        nll=nll,
    )


def _is_better_fallback(candidate: EvalMetrics, current: EvalMetrics) -> bool:
    return candidate.keep_fpr < current.keep_fpr or (
        candidate.keep_fpr == current.keep_fpr and candidate.top1_acc > current.top1_acc
    )


def sweep_fusion_params(
    records: list[ScoredRecord],
    temperature: float,
    *,
    max_keep_fpr: float = 0.015,
) -> tuple[FusionConfig, EvalMetrics]:
    """Grid-search Stage 4 ``FusionConfig`` maximizing Top-1 + AutoCorrect under FPR cap.

    Args:
        records: Scored validation records.
        temperature: Calibrated Stage 3 temperature.
        max_keep_fpr: Maximum permitted false-overwrite rate on ``keep_original`` items.

    Returns:
        Tuple of ``(best_config, best_metrics)``.
    """
    best_cfg = FusionConfig(0.35, 1.0, 0.15, 0.45, 0.70, 0.35)
    best_metrics = evaluate_fusion(records, temperature, best_cfg)
    best_score = -1.0
    fallback_cfg, fallback_metrics = best_cfg, best_metrics
    found_feasible = False

    grid = itertools.product(
        (0.10, 0.25, 0.40, 0.60),
        (0.15, 0.35, 0.60, 1.00, 1.50, 2.25, 3.00),
        (0.45, 0.85, 1.25, 1.75, 2.50, 3.50),
        (0.70, 0.75, 0.80, 0.85, 0.90, 0.95),
    )
    for alpha, gamma_oov, gamma_in, tau_auto in grid:
        cfg = FusionConfig(alpha, 1.0, gamma_oov, gamma_in, tau_auto, 0.35)
        metrics = evaluate_fusion(records, temperature, cfg)
        if _is_better_fallback(metrics, fallback_metrics):
            fallback_cfg, fallback_metrics = cfg, metrics
        if metrics.keep_fpr > max_keep_fpr:
            continue
        found_feasible = True
        score = (
            0.55 * metrics.top1_acc
            + 0.25 * metrics.auto_precision
            + 0.20 * metrics.auto_coverage
        )
        if score > best_score:
            best_score, best_cfg, best_metrics = score, cfg, metrics

    return (
        (best_cfg, best_metrics) if found_feasible else (fallback_cfg, fallback_metrics)
    )


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Fit DistilBERT MLM temperature and Stage 4 FusionParams."
    )
    parser.add_argument(
        "--calib-dir",
        type=Path,
        required=True,
        help="Directory containing train_calib.jsonl, val_calib.jsonl, test_calib.jsonl.",
    )
    parser.add_argument(
        "--max-keep-fpr",
        type=float,
        default=0.015,
        help="Maximum allowed false-overwrite rate on keep_original records (default: 0.015).",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    """CLI entry point for fitting DistilBERT MLM calibration parameters.

    Args:
        argv: Optional CLI argument list.

    Returns:
        Exit code (0 on success, 1 if no scored records exist).
    """
    args = _build_parser().parse_args(argv)
    calib_dir = args.calib_dir.resolve()
    train = load_scored_jsonl(calib_dir / "train_calib.jsonl")
    val = load_scored_jsonl(calib_dir / "val_calib.jsonl")
    test = load_scored_jsonl(calib_dir / "test_calib.jsonl")

    if not train:
        print("ALERT: No scored records with raw_logits found in train_calib.jsonl.")
        return 1

    eval_split = val if val else train
    before_nll, before_ece = _compute_nll_and_ece(eval_split, 1.0)
    t_opt = calibrate_temperature(train)
    after_nll, after_ece = _compute_nll_and_ece(eval_split, t_opt)

    best_cfg, val_m = sweep_fusion_params(
        eval_split, t_opt, max_keep_fpr=args.max_keep_fpr
    )
    test_m = evaluate_fusion(test, t_opt, best_cfg) if test else val_m

    print(
        f"Loaded scored records: train={len(train)}, val={len(val)}, test={len(test)}"
    )
    print(
        f"Temperature: old=1.000000 (NLL={before_nll:.4f}, ECE={before_ece:.4f}) "
        f"-> fitted={t_opt:.6f} (NLL={after_nll:.4f}, ECE={after_ece:.4f})"
    )
    print(
        f"Val  metrics: RawMLM={val_m.raw_mlm_top1:.3f}, FusedTop1={val_m.top1_acc:.3f}, "
        f"AutoPrec={val_m.auto_precision:.3f}, AutoCov={val_m.auto_coverage:.3f}, "
        f"KeepFPR={val_m.keep_fpr:.4f}"
    )
    print(
        f"Test metrics: RawMLM={test_m.raw_mlm_top1:.3f}, FusedTop1={test_m.top1_acc:.3f}, "
        f"AutoPrec={test_m.auto_precision:.3f}, AutoCov={test_m.auto_coverage:.3f}, "
        f"KeepFPR={test_m.keep_fpr:.4f}"
    )
    print("\n--- Paste into crates/gremlin-app/src/proofread/ranker.rs ---")
    print(f"const MLM_TEMP_CHOICE: f32 = {t_opt:.7f};")
    print("FusionParams {")
    print(f"    alpha: {best_cfg.alpha:.2f},")
    print(f"    beta: {best_cfg.beta:.2f},")
    print(f"    gamma_oov: {best_cfg.gamma_oov:.2f},")
    print(f"    gamma_in_vocab: {best_cfg.gamma_in_vocab:.2f},")
    print(f"    tau_auto: {best_cfg.tau_auto:.2f},")
    print(f"    tau_suggest: {best_cfg.tau_suggest:.2f},")
    print("}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
