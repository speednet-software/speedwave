import assert from "node:assert/strict";
import { test } from "node:test";
import { withConsent } from "../src/sw/consent-queue.ts";

test("a new consent goes last and replaces a pending one for the same origin", () => {
  const pending = [
    { origin: "https://a.example", address: null },
    { origin: "https://b.example", address: null },
  ] as const;
  assert.deepEqual(withConsent(pending, { origin: "https://a.example", address: "https://a.example/x" }), [
    { origin: "https://b.example", address: null },
    { origin: "https://a.example", address: "https://a.example/x" },
  ]);
  assert.deepEqual(pending.length, 2);
});

test("a consent for a site keeps the address the person is shown until another address replaces it", () => {
  const pending = [{ origin: "https://a.example", address: "https://a.example/x" }] as const;
  assert.deepEqual(withConsent(pending, { origin: "https://a.example", address: null }), [
    { origin: "https://a.example", address: "https://a.example/x" },
  ]);
  assert.deepEqual(withConsent(pending, { origin: "https://a.example", address: "https://a.example/y" }), [
    { origin: "https://a.example", address: "https://a.example/y" },
  ]);
});

test("at most 20 consents wait, the oldest goes first", () => {
  const pending = Array.from({ length: 20 }, (_, i) => ({ origin: `https://s${i}.example`, address: null }));
  const queued = withConsent(pending, { origin: "https://new.example", address: null });
  assert.equal(queued.length, 20);
  assert.equal(queued[0]?.origin, "https://s1.example");
  assert.equal(queued.at(-1)?.origin, "https://new.example");
});
