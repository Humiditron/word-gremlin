/*
######################################################
||                                                  ||
||  File:       types.ts                            ||
||  Abstract:   Proofread types & UTF-8 helpers.    ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

/** @fileoverview Shared TypeScript contracts and UTF-8 byte-offset helpers for Proofread Review. */

export type ParagraphKind = "prose" | "mixed" | "code";
export type BlockOverride = "force_prose" | "force_code";
export type IssueOrigin = "tier1" | "smart_ranked" | "pass2_llm";
export type AuthorizationTier = "auto_correct" | "suggest" | "retain";
export type OrphanResolution = "restore_original" | "keep_live_and_resume" | "discard_backup";
export type RankerModelKind = "masked_lm" | "custom_masked_lm";
export type SkipReason =
  "empty" | "exceeds_byte_limit" | "code_or_url" | "high_symbol_density" | "code_block";

export interface TextSpan {
  start_byte: number;
  end_byte: number;
}

export interface ParagraphBlock {
  id: number;
  start_byte: number;
  end_byte: number;
  prose_score: number;
  kind: ParagraphKind;
  manual_override: BlockOverride | null;
  masked_spans: TextSpan[];
  skip_reason?: SkipReason | null;
}

export interface ProofreadIssue {
  id: number;
  block_id: number;
  start_byte: number;
  end_byte: number;
  original: string;
  suggestion: string;
  alternatives: string[];
  category: string;
  message: string;
  origin: IssueOrigin;
  rank_note?: string | null;
  fast_resolved?: boolean;
  auth_tier?: AuthorizationTier;
}

export interface ProofreadReport {
  blocks: ParagraphBlock[];
  issues: ProofreadIssue[];
  elapsed_ms: number;
  prose_word_count: number;
  skipped_block_count?: number;
  confusable_probes_truncated?: boolean;
}

export interface ProofreadPass1Response {
  report: ProofreadReport;
  wgb_staged: boolean;
  wgb_path: string | null;
}

export interface Pass2AnchoredIssue {
  start_byte: number;
  end_byte: number;
  original: string;
  suggestion: string;
  category: string;
  message: string;
}

export interface Pass2ChunkEvent {
  chunk_index: number;
  total_chunks: number;
  issues: Pass2AnchoredIssue[];
  done: boolean;
  cancelled: boolean;
}

export interface SmartRankingConfig {
  enabled: boolean;
  model_id: string;
  automate_threshold: number;
  rank_code_vs_prose: boolean;
  rank_selection_pills: boolean;
  rank_hotfix: boolean;
}

export interface ProofreadConfig {
  enabled: boolean;
  auto_escalate_enabled: boolean;
  auto_escalate_words: number;
  hotkey: string;
  prose_threshold: number;
  code_threshold: number;
  phonetic_enabled: boolean;
  chunk_max_chars: number;
  auto_paste_on_apply: boolean;
  poll_wgb_on_startup: boolean;
  recent_doc_dirs: string[];
  smart_ranking: SmartRankingConfig;
}

export interface SmartRankUpdate {
  stage: string;
  completed: number;
  total: number;
  block_id: number | null;
  resolved_kind: ParagraphKind | null;
  issue_id: number | null;
  reranked_alternatives: string[] | null;
  confidence: number | null;
}

export interface RankerModelStatus {
  id: string;
  label: string;
  kind: RankerModelKind;
  size_hint: string;
  downloaded: boolean;
  active: boolean;
  custom: boolean;
  local_dir: string;
}

export interface DecisionDownloadProgress {
  model_id: string;
  file_name: string;
  downloaded_bytes: number;
  total_bytes: number;
  percent: number;
  stage: string;
}

export interface WgbMeta {
  schema_version: number;
  source_path: string;
  created_utc: string;
  session_pid: number;
  sha256_original: string;
  encoding: string;
}

export interface WgbOrphan {
  wgb_path: string;
  meta: WgbMeta;
  live_exists: boolean;
  live_matches_original: boolean;
}

export interface ProofreadLaunchPayload {
  source: string;
  text: string | null;
  file_path: string | null;
  orphans: WgbOrphan[];
}

export interface BytePatch {
  start_byte: number;
  end_byte: number;
  replacement: string;
}

export type IssueDecisionStatus = "pending" | "accepted" | "dismissed";

export interface IssueDecision {
  status: IssueDecisionStatus;
  replacement: string;
}

export type DocPaneMode = "edit" | "diff" | "preview";

const UTF8_ENCODER = new TextEncoder();
const UTF8_DECODER = new TextDecoder("utf-8", { fatal: false });

/**
 * Encode a UTF-16 JavaScript string into UTF-8 bytes matching Rust byte offsets.
 *
 * @param text - Input UTF-16 string.
 * @returns UTF-8 byte array.
 */
export function encodeUtf8(text: string): Uint8Array {
  return UTF8_ENCODER.encode(text);
}

/**
 * Slice a UTF-8 byte buffer cleanly by Rust `[startByte, endByte)` offsets.
 *
 * @param bytes - Full document UTF-8 bytes.
 * @param startByte - Inclusive start byte offset.
 * @param endByte - Exclusive end byte offset.
 * @returns Decoded UTF-8 substring.
 */
export function sliceUtf8Bytes(bytes: Uint8Array, startByte: number, endByte: number): string {
  const lo = Math.max(0, Math.min(startByte, bytes.length));
  const hi = Math.max(lo, Math.min(endByte, bytes.length));
  return UTF8_DECODER.decode(bytes.subarray(lo, hi));
}

/**
 * Apply non-overlapping UTF-8 byte patches in reverse offset order to produce preview/output text.
 *
 * @param text - Original document text.
 * @param patches - Accepted byte patches with UTF-8 `[start_byte, end_byte)` spans.
 * @returns Patched UTF-8 text.
 */
export function applyUtf8BytePatches(text: string, patches: readonly BytePatch[]): string {
  if (patches.length === 0) {
    return text;
  }
  const src = UTF8_ENCODER.encode(text);
  const sorted = [...patches].sort((a, b) => a.start_byte - b.start_byte);
  const chunks: Uint8Array[] = [];
  let cursor = 0;

  for (const patch of sorted) {
    if (
      patch.start_byte < cursor ||
      patch.end_byte < patch.start_byte ||
      patch.end_byte > src.length
    ) {
      continue;
    }
    if (patch.start_byte > cursor) {
      chunks.push(src.subarray(cursor, patch.start_byte));
    }
    chunks.push(UTF8_ENCODER.encode(patch.replacement));
    cursor = patch.end_byte;
  }
  if (cursor < src.length) {
    chunks.push(src.subarray(cursor));
  }

  let totalLen = 0;
  for (const c of chunks) {
    totalLen += c.length;
  }
  const merged = new Uint8Array(totalLen);
  let offset = 0;
  for (const c of chunks) {
    merged.set(c, offset);
    offset += c.length;
  }
  return UTF8_DECODER.decode(merged);
}
