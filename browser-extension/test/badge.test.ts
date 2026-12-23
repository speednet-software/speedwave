import assert from "node:assert/strict";
import { test } from "node:test";
import { badgeText, badgeTitle } from "../src/sw/badge.ts";
import type { SessionState, SessionTab } from "../src/shared/types.ts";

function tab(ref: string, paused: boolean): SessionTab {
  return { ref, tabId: 1, origin: "https://example.com", title: "", paused, blocker: null, originUnconfirmed: false, heldOrigin: null, openedByAgent: false, links: [] };
}

function session(halted: boolean, tabs: SessionTab[], waiting = 0): SessionState {
  const consents = Array.from({ length: waiting }, (_, i) => ({ origin: `https://s${i}.example`, address: null }));
  return { id: "s1", projectLabel: "p", level: "view", sites: { mode: "list", rules: [] }, groupId: 1, nextRef: 3, tabs, offered: [], halted, stoppedBy: halted ? "person" : null, denied: [], consents, allowedAddresses: [], downloadBlocked: false, unsettledSites: [], sitesNotAdded: [] };
}

test("the badge shows a stop before a waiting consent before a pause before a running operation", () => {
  assert.equal(badgeText(session(false, [tab("t1", true)], 1), 1, []), "?");
  assert.equal(badgeText(session(true, [tab("t1", true)], 2), 1, []), "!");
  assert.equal(badgeText(session(false, [tab("t1", false)], 1), 0, []), "?");
  assert.equal(badgeText(null, 0, []), "");
  assert.equal(badgeText(session(false, [tab("t1", false)]), 0, []), "");
  assert.equal(badgeText(session(false, [tab("t1", false)]), 1, []), "...");
  assert.equal(badgeText(null, 1, []), "...");
  assert.equal(badgeText(session(false, [tab("t1", false), tab("t2", true)]), 1, []), "II");
  assert.equal(badgeText(session(true, [tab("t1", false)]), 1, []), "!");
});

test("the badge title says what waits: a paused session, the first site to approve, a paused tab, work in progress", () => {
  assert.equal(badgeTitle(null, 0, []), "Speedwave");
  assert.equal(badgeTitle(null, 1, []), "Speedwave: the agent is working");
  assert.equal(badgeTitle(session(true, [tab("t1", false)], 1), 0, []), "Speedwave: p is paused");
  assert.equal(badgeTitle(session(false, [tab("t1", false)], 1), 0, []), "Speedwave: approve s0.example");
  assert.equal(badgeTitle(session(false, [tab("t1", false)], 3), 0, []), "Speedwave: approve s0.example and 2 more");
  assert.equal(badgeTitle(session(false, [tab("t1", true)]), 0, []), "Speedwave: another extension paused the agent");
  assert.equal(badgeTitle(session(false, [tab("t1", false)]), 1, []), "Speedwave: the agent is working in p");
  assert.equal(badgeTitle(session(false, []), 0, []), "Speedwave: p");
});

test("a waiting action consent of the current session puts ? on the badge and names the project, after a stop", () => {
  assert.equal(badgeText(session(false, [tab("t1", true)]), 1, ["s1"]), "?");
  assert.equal(badgeText(session(false, [tab("t1", false)]), 0, ["s0"]), "", "a request of another session does not count");
  assert.equal(badgeText(null, 0, ["s1"]), "");
  assert.equal(badgeText(session(true, [tab("t1", false)]), 0, ["s1"]), "!");
  assert.equal(badgeTitle(session(false, [tab("t1", false)]), 0, ["s1"]), "Speedwave: approve an action in p");
  assert.equal(badgeTitle(session(false, [tab("t1", false)], 2), 0, ["s1", "s0", "s1"]), "Speedwave: approve an action in p and 3 more");
  assert.equal(badgeTitle(session(false, [tab("t1", false)]), 0, ["s0"]), "Speedwave: p");
  assert.equal(badgeTitle(session(true, [tab("t1", false)]), 0, ["s1"]), "Speedwave: p is paused");
});
