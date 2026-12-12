import assert from "node:assert/strict";
import { test } from "node:test";
import { withConsent } from "../src/sw/consent-queue.ts";

test("a new consent goes last and replaces a pending one for the same origin", () => {
  const pending = [
    { origin: "https://a.example", mode: "first_use" },
    { origin: "https://b.example", mode: "ask" },
  ] as const;
  assert.deepEqual(withConsent(pending, { origin: "https://a.example", mode: "ask" }), [
    { origin: "https://b.example", mode: "ask" },
    { origin: "https://a.example", mode: "ask" },
  ]);
  assert.deepEqual(pending.length, 2);
});

test("at most 20 consents wait, the oldest goes first", () => {
  const pending = Array.from({ length: 20 }, (_, i) => ({ origin: `https://s${i}.example`, mode: "first_use" as const }));
  const queued = withConsent(pending, { origin: "https://new.example", mode: "first_use" });
  assert.equal(queued.length, 20);
  assert.equal(queued[0]?.origin, "https://s1.example");
  assert.equal(queued.at(-1)?.origin, "https://new.example");
});
