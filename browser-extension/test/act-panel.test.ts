import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { addHistory, resetActPanel } from "../src/sw/act-panel.ts";
import type { ActState } from "../src/shared/types.ts";
import { installFakeChrome, type FakeChrome } from "./support/fake-chrome.ts";

let fake: FakeChrome;

beforeEach(async () => {
  fake = installFakeChrome();
  await resetActPanel();
});

function history(): ActState["history"] {
  return (fake.session.data.get("act") as ActState).history;
}

test("the history keeps the last 50 entries of the session with their time and origin", async () => {
  for (let i = 1; i <= 52; i++) {
    await addHistory({ session: "s1", text: `Clicking "Row ${i}"`, outcome: "done", origin: "https://jira.example.com", at: 1_000 + i });
  }
  const kept = history();
  assert.equal(kept.length, 50);
  assert.deepEqual(kept[0], { session: "s1", text: 'Clicking "Row 3"', outcome: "done", count: 1, at: 1_003, origin: "https://jira.example.com" });
  assert.equal(kept.at(-1)?.text, 'Clicking "Row 52"');
});

test("a repeat of the last entry counts on it and moves its time to the repeat", async () => {
  await addHistory({ session: "s1", text: "Reading the page", outcome: "done", origin: "https://jira.example.com", at: 1_000 });
  await addHistory({ session: "s1", text: "Reading the page", outcome: "done", origin: "https://jira.example.com", at: 4_500 });
  assert.deepEqual(history(), [{ session: "s1", text: "Reading the page", outcome: "done", count: 2, at: 4_500, origin: "https://jira.example.com" }]);
});

test("the same text on another site or with another result is a new entry", async () => {
  await addHistory({ session: "s1", text: "Reading the page", outcome: "done", origin: "https://jira.example.com", at: 1 });
  await addHistory({ session: "s1", text: "Reading the page", outcome: "done", origin: "https://gitlab.example.com", at: 2 });
  await addHistory({ session: "s1", text: "Reading the page", outcome: "TIMEOUT", origin: "https://gitlab.example.com", at: 3 });
  assert.deepEqual(
    history().map((h) => [h.origin, h.outcome, h.count]),
    [
      ["https://jira.example.com", "done", 1],
      ["https://gitlab.example.com", "done", 1],
      ["https://gitlab.example.com", "TIMEOUT", 1],
    ],
  );
});

test("an entry of a new session drops the entries of the previous one", async () => {
  await addHistory({ session: "s1", text: "Reading the page", outcome: "done", origin: "https://jira.example.com", at: 1 });
  await addHistory({ session: "s2", text: "Listing tabs", outcome: "done", origin: "", at: 2 });
  assert.deepEqual(history(), [{ session: "s2", text: "Listing tabs", outcome: "done", count: 1, at: 2, origin: "" }]);
});
