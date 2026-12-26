/*
######################################################
||                                                  ||
||  File:       ipc_errors.ts                       ||
||  Abstract:   Centralized IPC error logging.      ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { invoke } from "@tauri-apps/api/core";

/**
 * Centralized IPC / WebView error logger (WG-PAT-015 / WG-PAT-026).
 *
 * Replaces silent `.catch(() => {})`, empty `catch {}`, and unhandled `void`
 * promises so broken Tauri commands, rejected audio playback, and failed
 * persistence calls surface in both DevTools and `.word-gremlin/logs/word-gremlin.log`.
 */
export function logFrontendError(
  level: "info" | "warn" | "error",
  context: string,
  err: unknown,
): void {
  const message =
    err instanceof Error
      ? err.stack !== undefined && err.stack !== ""
        ? err.stack
        : err.message
      : String(err);
  if (level === "error") {
    console.error(`[word-gremlin] ${context}:`, err);
  } else if (level === "info") {
    console.info(`[word-gremlin] ${context}:`, err);
  } else {
    console.warn(`[word-gremlin] ${context}:`, err);
  }
  if (context === "log_frontend_error" || typeof window === "undefined") {
    return;
  }
  void invoke("log_frontend_error", { level, context, message }).catch(() => {
    // Avoid recursive logging if the Tauri IPC bridge itself is unavailable.
  });
}

export function logIpcError(op: string, err: unknown): void {
  logFrontendError("warn", `${op} failed`, err);
}

/**
 * Attaches a non-fatal `.catch()` logger to a fire-and-forget async operation
 * so rejections never become unhandled promise rejections (WG-PAT-026).
 */
export function fireAndLog(maybePromise: unknown, op: string): void {
  if (maybePromise instanceof Promise) {
    void maybePromise.catch((err: unknown) => logIpcError(op, err));
  }
}

/**
 * Resolves an optional IPC call to `null` on failure while logging the
 * underlying error so degraded startup never masks broken commands.
 */
export function optionalIpc<T>(promise: Promise<T>, op: string): Promise<T | null> {
  return promise.catch((err: unknown) => {
    logIpcError(op, err);
    return null;
  });
}
