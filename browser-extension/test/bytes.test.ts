import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { test } from "node:test";
import { base64urlDecode, base64urlEncode, lp } from "../src/sw/bytes.ts";

test("base64url matches Node for every length", () => {
  for (let n = 0; n < 70; n++) {
    const bytes = randomBytes(n);
    const text = base64urlEncode(bytes);
    assert.equal(text, bytes.toString("base64url"));
    assert.deepEqual(Buffer.from(base64urlDecode(text) ?? []), bytes);
  }
});

test("base64url decoding rejects padding, foreign characters and non-canonical tails", () => {
  for (const bad of ["AA==", "A", "AB+/", "AB c", "AB"]) {
    assert.equal(base64urlDecode(bad), null, bad);
  }
  assert.deepEqual(base64urlDecode("AA"), new Uint8Array([0]));
});

test("lp is a 4-byte big-endian UTF-8 length prefix", () => {
  assert.deepEqual([...lp("é")], [0, 0, 0, 2, 0xc3, 0xa9]);
  assert.deepEqual([...lp("")], [0, 0, 0, 0]);
});
