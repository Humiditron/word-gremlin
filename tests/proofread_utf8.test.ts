/*
######################################################
||                                                  ||
||  File:       proofread_utf8.test.ts              ||
||  Abstract:   Proofread UTF-8 offset tests.       ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { applyUtf8BytePatches, encodeUtf8, sliceUtf8Bytes } from "../ui/proofread/types.ts";

describe("proofread UTF-8 byte-offset helpers", () => {
  it("slices multibyte UTF-8 text accurately using Rust byte spans", () => {
    const text = "Hello — café — enuff!";
    const bytes = encodeUtf8(text);
    const enuffStart = encodeUtf8("Hello — café — ").length;
    const enuffEnd = enuffStart + encodeUtf8("enuff").length;
    assert.equal(sliceUtf8Bytes(bytes, enuffStart, enuffEnd), "enuff");
  });

  it("applies multiple non-overlapping UTF-8 byte patches preserving multibyte characters", () => {
    const text = "I recieve teh café — enuff!";
    const recieveStart = encodeUtf8("I ").length;
    const tehStart = encodeUtf8("I recieve ").length;
    const enuffStart = encodeUtf8("I recieve teh café — ").length;

    const patched = applyUtf8BytePatches(text, [
      { start_byte: enuffStart, end_byte: enuffStart + 5, replacement: "enough" },
      { start_byte: recieveStart, end_byte: recieveStart + 7, replacement: "receive" },
      { start_byte: tehStart, end_byte: tehStart + 3, replacement: "the" },
    ]);
    assert.equal(patched, "I receive the café — enough!");
  });

  it("skips overlapping or out-of-bounds patches without corrupting text", () => {
    const text = "abcdef";
    const patched = applyUtf8BytePatches(text, [
      { start_byte: 1, end_byte: 4, replacement: "XYZ" },
      { start_byte: 2, end_byte: 5, replacement: "OVERLAP" },
      { start_byte: 10, end_byte: 12, replacement: "OOB" },
    ]);
    assert.equal(patched, "aXYZef");
  });
});
