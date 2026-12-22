import assert from "node:assert/strict";
import { test } from "node:test";
import { TEXT_FINGERPRINT } from "../src/sw/debugger.ts";
import { textFingerprintOf } from "../src/sw/fingerprint.ts";

test("TEXT_FINGERPRINT in the page and textFingerprintOf in the service worker give the same FNV-1a fingerprint of a text", () => {
  const page = new Function(`return ${TEXT_FINGERPRINT}`)() as (this: { textContent: string | null }) => unknown;
  const known: [string, string][] = [
    ["", "0:2166136261"],
    ["a", "1:3826002220"],
    ["foobar", "6:3214735720"],
  ];
  for (const [text, fingerprint] of known) {
    assert.equal(page.call({ textContent: text }), fingerprint, text);
    assert.equal(textFingerprintOf(text), fingerprint, text);
  }
  assert.equal(page.call({ textContent: null }), "0:2166136261");
  for (const text of ["zażółć gęślą jaźń", "\u{1F600} \u{20BB7}", "a\u0000b\nc", "x".repeat(100_000)]) {
    assert.equal(page.call({ textContent: text }), textFingerprintOf(text), text.slice(0, 20));
  }
  assert.equal(textFingerprintOf("\u{1F600}").split(":")[0], "2");
});
