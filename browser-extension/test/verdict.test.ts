import assert from "node:assert/strict";
import { test } from "node:test";
import { targetVerdict } from "../src/sw/verdict.ts";

const list = { denied: ["https://declined.example.com"], sites: { mode: "list", rules: ["*.example.com"] } } as const;
const ask = { denied: [], sites: { mode: "ask", rules: [] } } as const;

test("a target on the fixed denylist is refused before any rule, a declined one is CONSENT_DENIED", () => {
  assert.deepEqual(targetVerdict(list, "https://accounts.google.com", []), { refusal: "ORIGIN_DENIED_FIXED", consent: null });
  assert.deepEqual(targetVerdict(list, "https://declined.example.com", ["https://declined.example.com"]), {
    refusal: "CONSENT_DENIED",
    consent: null,
  });
});

test("an allowed target goes once confirmed in the profile and otherwise waits for a first-use consent", () => {
  assert.deepEqual(targetVerdict(list, "https://docs.example.com", ["https://docs.example.com"]), { refusal: null, consent: null });
  assert.deepEqual(targetVerdict(list, "https://docs.example.com", []), {
    refusal: "CONSENT_PENDING",
    consent: { origin: "https://docs.example.com", mode: "first_use" },
  });
});

test("a target outside the rules is ORIGIN_NOT_ALLOWED in list mode and waits for an ask consent in ask mode, unless no rule can name it", () => {
  assert.deepEqual(targetVerdict(list, "https://other.test", []), { refusal: "ORIGIN_NOT_ALLOWED", consent: null });
  assert.deepEqual(targetVerdict(ask, "https://other.test", []), {
    refusal: "CONSENT_PENDING",
    consent: { origin: "https://other.test", mode: "ask" },
  });
  assert.deepEqual(targetVerdict(ask, "http://10.0.0.1", []), { refusal: "ORIGIN_NOT_ALLOWED", consent: null });
});
