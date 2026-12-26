/*
######################################################
||                                                  ||
||  File:       lifecycle.test.ts                   ||
||  Abstract:   Lifecycle scope unit tests.         ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { DisposableBag, LatestRequestGate, ScopedTimer } from "../ui/lifecycle.ts";

describe("DisposableBag", () => {
  it("aborts registered EventTarget listeners on dispose", () => {
    const bag = new DisposableBag();
    const target = new EventTarget();
    let count = 0;

    bag.listen(target, "ping", () => {
      count += 1;
    });

    target.dispatchEvent(new Event("ping"));
    assert.equal(count, 1);
    assert.equal(bag.signal.aborted, false);

    bag.dispose();
    assert.equal(bag.signal.aborted, true);

    target.dispatchEvent(new Event("ping"));
    assert.equal(count, 1);
  });

  it("runs cleanups in reverse (LIFO) order and is idempotent", () => {
    const bag = new DisposableBag();
    const order: string[] = [];

    bag.add(() => order.push("first"));
    bag.add(() => order.push("second"));
    bag.add(() => order.push("third"));

    bag.dispose();
    bag.dispose();
    assert.deepEqual(order, ["third", "second", "first"]);
  });

  it("invokes cleanups added after dispose immediately and ignores late listen()", () => {
    const bag = new DisposableBag();
    bag.dispose();

    let lateRan = false;
    bag.add(() => {
      lateRan = true;
    });
    assert.equal(lateRan, true);

    const target = new EventTarget();
    let fired = false;
    bag.listen(target, "late", () => {
      fired = true;
    });
    target.dispatchEvent(new Event("late"));
    assert.equal(fired, false);
  });

  it("continues running remaining cleanups if one cleanup throws", () => {
    const bag = new DisposableBag();
    const ran: string[] = [];
    const origWarn = console.warn;
    let warnCalls = 0;
    console.warn = () => {
      warnCalls += 1;
    };

    try {
      bag.add(() => ran.push("outer"));
      bag.add(() => {
        throw new Error("boom");
      });
      bag.add(() => ran.push("inner"));

      bag.dispose();
      assert.deepEqual(ran, ["inner", "outer"]);
      assert.equal(warnCalls, 1);
    } finally {
      console.warn = origWarn;
    }
  });
});

describe("LatestRequestGate", () => {
  it("invalidates superseded tokens and supports explicit invalidate()", () => {
    const gate = new LatestRequestGate();
    const first = gate.next();
    assert.equal(gate.isCurrent(first), true);

    const second = gate.next();
    assert.equal(gate.isCurrent(first), false);
    assert.equal(gate.isCurrent(second), true);

    gate.invalidate();
    assert.equal(gate.isCurrent(second), false);
  });
});

describe("ScopedTimer", () => {
  it("replaces pending schedules and cancels cleanly when its DisposableBag disposes", async () => {
    const bag = new DisposableBag();
    const timer = new ScopedTimer(bag);
    const fired: string[] = [];

    timer.schedule(40, () => fired.push("first"));
    assert.equal(timer.isActive(), true);
    timer.schedule(15, () => fired.push("second"));
    await new Promise((resolve) => globalThis.setTimeout(resolve, 60));
    assert.deepEqual(fired, ["second"]);
    assert.equal(timer.isActive(), false);

    timer.schedule(25, () => fired.push("after-dispose"));
    bag.dispose();
    assert.equal(timer.isActive(), false);
    await new Promise((resolve) => globalThis.setTimeout(resolve, 45));
    assert.deepEqual(fired, ["second"]);
  });
});
