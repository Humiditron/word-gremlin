import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { DisposableBag } from "../src/lifecycle.ts";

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
