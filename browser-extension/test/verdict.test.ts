import assert from "node:assert/strict";
import { test } from "node:test";
import { targetVerdict } from "../src/sw/verdict.ts";

const list = { denied: ["https://declined.example.com"], sites: { mode: "list", rules: ["*.example.com"] } } as const;
const ask = { denied: [], sites: { mode: "ask", rules: ["https://docs.example.com"] } } as const;

test("a target on the fixed denylist is refused before any rule, a declined one is CONSENT_DENIED", () => {
  assert.deepEqual(targetVerdict(list, "https://accounts.google.com", null), { refusal: "ORIGIN_DENIED_FIXED", consent: null });
  assert.deepEqual(targetVerdict(list, "https://declined.example.com", null), { refusal: "CONSENT_DENIED", consent: null });
});

test("an allowed target goes without a confirmation in Chrome", () => {
  assert.deepEqual(targetVerdict(list, "https://docs.example.com", null), { refusal: null, consent: null });
  assert.deepEqual(targetVerdict(ask, "https://docs.example.com", "https://docs.example.com/x?q=1"), { refusal: null, consent: null });
});

test("a target outside the rules is ORIGIN_NOT_ALLOWED in list mode and waits for an ask consent with the address in ask mode, unless no rule can name it", () => {
  assert.deepEqual(targetVerdict(list, "https://other.test", null), { refusal: "ORIGIN_NOT_ALLOWED", consent: null });
  assert.deepEqual(targetVerdict(ask, "https://other.test", null), {
    refusal: "CONSENT_PENDING",
    consent: { origin: "https://other.test", address: null },
  });
  assert.deepEqual(targetVerdict(ask, "https://other.test", "https://other.test/a/b?c=d"), {
    refusal: "CONSENT_PENDING",
    consent: { origin: "https://other.test", address: "https://other.test/a/b?c=d" },
  });
  assert.deepEqual(targetVerdict(ask, "http://10.0.0.1", null), { refusal: "ORIGIN_NOT_ALLOWED", consent: null });
});
