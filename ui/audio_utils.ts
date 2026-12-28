/*
######################################################
||                                                  ||
||  File:       audio_utils.ts                      ||
||  Abstract:   Shared WebAudio decode & stop utils.||
||  Date:       12/28/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { logIpcError } from "./ipc_errors";

/**
 * Decodes a base64-encoded binary audio chunk into a fresh `ArrayBuffer`
 * suitable for `AudioContext.decodeAudioData`.
 */
export function decodeBase64ToArrayBuffer(b64: string): ArrayBuffer {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i += 1) {
    bytes[i] = bin.charCodeAt(i);
  }
  return bytes.buffer;
}

/**
 * Lazily creates an `AudioContext` and resumes it if suspended by browser
 * autoplay policy.
 */
export async function ensureResumedAudioContext(
  existing: AudioContext | null,
): Promise<AudioContext> {
  const ctx = existing ?? new AudioContext();
  if (ctx.state === "suspended") {
    await ctx.resume();
  }
  return ctx;
}

/**
 * Stops (and optionally disconnects) active `AudioBufferSourceNode` instances.
 * `InvalidStateError` is expected when a node finished naturally before `stop()`.
 */
export function stopAudioSources(
  sources: Iterable<AudioBufferSourceNode>,
  options: { disconnect?: boolean } = {},
): void {
  const shouldDisconnect = options.disconnect ?? false;
  for (const src of sources) {
    try {
      src.stop();
      if (shouldDisconnect) {
        src.disconnect();
      }
    } catch (err: unknown) {
      const isAlreadyStopped = err instanceof DOMException && err.name === "InvalidStateError";
      if (!isAlreadyStopped) {
        logIpcError("audioSource.stop", err);
      }
    }
  }
}
