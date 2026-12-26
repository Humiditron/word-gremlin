/*
######################################################
||                                                  ||
||  File:       track_ticker.ts                     ||
||  Abstract:   Car-radio rotating text ring buffer.||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

export const DEFAULT_TICKER_WINDOW_CHARS = 24;
export const DEFAULT_TICKER_SEPARATOR = "   •   ";
export const TICKER_INITIAL_DWELL_MS = 1400;
export const TICKER_STEP_MS = 220;
export const TICKER_WRAP_DWELL_MS = 1100;

export interface TrackTickerOptions {
  windowChars?: number;
  separator?: string;
}

function splitGraphemes(text: string): string[] {
  if (typeof Intl !== "undefined" && typeof Intl.Segmenter === "function") {
    const segmenter = new Intl.Segmenter(undefined, { granularity: "grapheme" });
    return Array.from(segmenter.segment(text), (part) => part.segment);
  }
  return Array.from(text);
}

/**
 * Fixed-width car-stereo / VFD rotating character buffer.
 *
 * When a track title exceeds `windowChars`, each `step()` pops the leading
 * grapheme cluster and appends it to the tail (with a separator gap between
 * loops) so the text scrolls cleanly across a monospace viewport.
 */
export class TrackTickerBuffer {
  private readonly windowChars: number;
  private readonly separator: string;

  private sourceText = "";
  private ring: string[] = [];
  private offset = 0;
  private overflowing = false;

  constructor(options: TrackTickerOptions = {}) {
    this.windowChars = Math.max(4, options.windowChars ?? DEFAULT_TICKER_WINDOW_CHARS);
    this.separator = options.separator ?? DEFAULT_TICKER_SEPARATOR;
  }

  public get text(): string {
    return this.sourceText;
  }

  public get isOverflowing(): boolean {
    return this.overflowing;
  }

  public get isAtStart(): boolean {
    return this.offset === 0;
  }

  /**
   * Loads a track label into the ring buffer.
   *
   * Returns `false` when the normalized text matches the current track so
   * periodic playback status polls do not snap the display back to offset 0.
   */
  public setText(rawText: string): boolean {
    const normalized = rawText.trim();
    if (normalized === this.sourceText) {
      return false;
    }

    this.sourceText = normalized;
    this.offset = 0;

    if (normalized === "") {
      this.ring = [];
      this.overflowing = false;
      return true;
    }

    const glyphs = splitGraphemes(normalized);
    this.overflowing = glyphs.length > this.windowChars;
    this.ring = this.overflowing ? [...glyphs, ...splitGraphemes(this.separator)] : glyphs;
    return true;
  }

  public clear(): void {
    this.sourceText = "";
    this.ring = [];
    this.offset = 0;
    this.overflowing = false;
  }

  public currentFrame(): string {
    if (!this.overflowing) {
      return this.sourceText;
    }
    return this.ring.slice(0, this.windowChars).join("");
  }

  /**
   * Pops the front grapheme and appends it to the back of the ring buffer,
   * returning the next visible window slice.
   */
  public step(): string {
    if (!this.overflowing || this.ring.length === 0) {
      return this.currentFrame();
    }
    const popped = this.ring.shift();
    if (popped !== undefined) {
      this.ring.push(popped);
      this.offset = (this.offset + 1) % this.ring.length;
    }
    return this.currentFrame();
  }

  public nextDelayMs(): number {
    return this.offset === 0 ? TICKER_WRAP_DWELL_MS : TICKER_STEP_MS;
  }
}
