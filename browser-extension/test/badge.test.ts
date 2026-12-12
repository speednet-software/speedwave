import assert from "node:assert/strict";
import { test } from "node:test";
import { badgeText } from "../src/sw/badge.ts";
import type { SessionState, SessionTab } from "../src/shared/types.ts";

function tab(ref: string, paused: boolean): SessionTab {
  return { ref, tabId: 1, origin: "https://example.com", title: "", paused, blocker: null, originUnconfirmed: false, awaitingConsent: false, openedByAgent: false, links: [] };
}

function session(halted: boolean, tabs: SessionTab[], waiting = 0): SessionState {
  const consents = Array.from({ length: waiting }, (_, i) => ({ origin: `https://s${i}.example`, mode: "ask" as const }));
  return { id: "s1", projectLabel: "p", level: "view", sites: { mode: "list", rules: [] }, groupId: 1, nextRef: 3, tabs, offered: [], halted, denied: [], consents, downloadBlocked: false, unsettledSites: [], sitesNotAdded: [] };
}

test("the badge shows a stop before a waiting consent before a pause before a running operation", () => {
  assert.equal(badgeText(session(false, [tab("t1", true)], 1), 1), "?");
  assert.equal(badgeText(session(true, [tab("t1", true)], 2), 1), "!");
  assert.equal(badgeText(session(false, [tab("t1", false)], 1), 0), "?");
  assert.equal(badgeText(null, 0), "");
  assert.equal(badgeText(session(false, [tab("t1", false)]), 0), "");
  assert.equal(badgeText(session(false, [tab("t1", false)]), 1), "...");
  assert.equal(badgeText(null, 1), "...");
  assert.equal(badgeText(session(false, [tab("t1", false), tab("t2", true)]), 1), "II");
  assert.equal(badgeText(session(true, [tab("t1", false)]), 1), "!");
});
