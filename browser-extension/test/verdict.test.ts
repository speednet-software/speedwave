import assert from "node:assert/strict";
import { test } from "node:test";
import { targetVerdict } from "../src/sw/verdict.ts";

const list = { denied: ["https://declined.example.com"], sites: { mode: "list", rules: ["*.example.com"] } } as const;
const ask = { denied: [], sites: { mode: "ask", rules: [] } } as const;

test("a target on the fixed denylist is refused before any rule, a declined one is CONSENT_DENIED", () => {
  assert.equal(targetVerdict(list, "https://accounts.google.com", []), "ORIGIN_DENIED_FIXED");
  assert.equal(targetVerdict(list, "https://declined.example.com", ["https://declined.example.com"]), "CONSENT_DENIED");
});

test("an allowed target goes once confirmed in the profile and otherwise names a first-use consent", () => {
  assert.equal(targetVerdict(list, "https://docs.example.com", ["https://docs.example.com"]), null);
  assert.deepEqual(targetVerdict(list, "https://docs.example.com", []), { origin: "https://docs.example.com", mode: "first_use" });
});

test("a target outside the rules is ORIGIN_NOT_ALLOWED in list mode and names an ask consent in ask mode, unless no rule can name it", () => {
  assert.equal(targetVerdict(list, "https://other.test", []), "ORIGIN_NOT_ALLOWED");
  assert.deepEqual(targetVerdict(ask, "https://other.test", []), { origin: "https://other.test", mode: "ask" });
  assert.equal(targetVerdict(ask, "http://10.0.0.1", []), "ORIGIN_NOT_ALLOWED");
});
