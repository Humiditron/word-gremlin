/*
######################################################
||                                                  ||
||  File:       track_ticker.test.ts                ||
||  Abstract:   Car-radio ticker buffer unit tests. ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  TICKER_STEP_MS,
  TICKER_WRAP_DWELL_MS,
  TrackTickerBuffer,
} from "../ui/workbench/track_ticker.ts";

describe("TrackTickerBuffer", () => {
  it("keeps short titles static without scrolling", () => {
    const ticker = new TrackTickerBuffer({ windowChars: 16 });
    assert.equal(ticker.setText("Daft Punk"), true);
    assert.equal(ticker.isOverflowing, false);
    assert.equal(ticker.currentFrame(), "Daft Punk");
    assert.equal(ticker.step(), "Daft Punk");
  });

  it("rotates overflowing titles by popping the front and appending to the back", () => {
    const ticker = new TrackTickerBuffer({ windowChars: 8, separator: " • " });
    assert.equal(ticker.setText("Boards of Canada"), true);
    assert.equal(ticker.isOverflowing, true);
    assert.equal(ticker.isAtStart, true);
    assert.equal(ticker.currentFrame(), "Boards o");

    assert.equal(ticker.step(), "oards of");
    assert.equal(ticker.isAtStart, false);
    assert.equal(ticker.nextDelayMs(), TICKER_STEP_MS);

    // Complete the remaining steps in the ring ("Boards of Canada" = 16 + " • " = 3 -> 19 total).
    for (let i = 0; i < 18; i += 1) {
      ticker.step();
    }
    assert.equal(ticker.isAtStart, true);
    assert.equal(ticker.currentFrame(), "Boards o");
    assert.equal(ticker.nextDelayMs(), TICKER_WRAP_DWELL_MS);
  });

  it("ignores repeated setText calls with the same track so polls do not reset scroll", () => {
    const ticker = new TrackTickerBuffer({ windowChars: 8, separator: " • " });
    ticker.setText("Midnight City — M83");
    ticker.step();
    ticker.step();
    const midFrame = ticker.currentFrame();

    assert.equal(ticker.setText("  Midnight City — M83  "), false);
    assert.equal(ticker.currentFrame(), midFrame);

    assert.equal(ticker.setText("Intro — The xx"), true);
    assert.equal(ticker.isAtStart, true);
    assert.equal(ticker.currentFrame(), "Intro — ");
  });

  it("preserves Unicode and emoji grapheme clusters during rotation", () => {
    const ticker = new TrackTickerBuffer({ windowChars: 6, separator: " • " });
    ticker.setText("🎧 Lo-Fi Café");
    assert.equal(ticker.currentFrame(), "🎧 Lo-F");
    assert.equal(ticker.step(), " Lo-Fi");
  });

  it("resets cleanly on clear()", () => {
    const ticker = new TrackTickerBuffer({ windowChars: 8 });
    ticker.setText("Long Track Title • Artist");
    ticker.step();
    ticker.clear();

    assert.equal(ticker.text, "");
    assert.equal(ticker.isOverflowing, false);
    assert.equal(ticker.currentFrame(), "");
  });
});
