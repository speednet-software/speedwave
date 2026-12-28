import assert from "node:assert/strict";
import { test } from "node:test";
import {
  agentState,
  connectionLabel,
  consentCopy,
  dockLabel,
  errorText,
  linkText,
  outcomeText,
  outcomeTone,
  screenshotPill,
  sessionPills,
  stateLabel,
  stopText,
} from "../src/panel/view.ts";
import { LINK_STATES } from "../src/shared/types.ts";

test("every link state has a sentence and a missing host is not called an uninstalled Desktop", () => {
  for (const state of LINK_STATES) {
    assert.ok(linkText(state).length > 0, state);
  }
  assert.doesNotMatch(linkText("host_missing"), /not installed/);
  assert.match(linkText("host_missing"), /Turn on the Browser integration/);
});

test("the status strip names the level and the site mode", () => {
  assert.deepEqual(sessionPills({ level: "browse", consent: "relaxed", sites: { mode: "ask", rules: [] } }), ["Browse", "asks about new sites"]);
  assert.deepEqual(sessionPills({ level: "act", consent: "ask", sites: { mode: "list", rules: ["https://example.com"] } }), [
    "Browse and act",
    "Careful",
    "only sites on the list",
  ]);
  assert.deepEqual(sessionPills({ level: "act", consent: "relaxed", sites: { mode: "ask", rules: [] } }), ["Browse and act", "Relaxed", "asks about new sites"]);
  assert.deepEqual(sessionPills({ level: "view", consent: "ask", sites: { mode: "list", rules: [] } }), ["View only", "only sites on the list"]);
});

test("the agent's state is paused before waiting, waiting before your turn, and your turn before working", () => {
  const all = { halted: true, asking: true, step: true, running: true };
  assert.equal(agentState(all), "paused");
  assert.equal(agentState({ ...all, halted: false }), "waiting");
  assert.equal(agentState({ ...all, halted: false, asking: false }), "step");
  assert.equal(agentState({ halted: false, asking: false, step: false, running: true }), "working");
  assert.equal(agentState({ halted: false, asking: false, step: false, running: false }), "idle");
});

test("the strip and the dock name the agent's state, and the dock says how many tabs it works in", () => {
  assert.equal(stateLabel("working"), "Agent working");
  assert.equal(stateLabel("waiting"), "Waiting for you");
  assert.equal(stateLabel("step"), "Your turn");
  assert.equal(stateLabel("paused"), "Paused");
  assert.equal(stateLabel("idle"), "Agent idle");
  assert.deepEqual(dockLabel("working", 2), { label: "Agent is working", sub: "in 2 tabs" });
  assert.deepEqual(dockLabel("working", 1), { label: "Agent is working", sub: "in 1 tab" });
  assert.deepEqual(dockLabel("waiting", 2), { label: "Agent is waiting", sub: "for your decision above" });
  assert.deepEqual(dockLabel("step", 2), { label: "Agent is waiting", sub: "for you to finish your step" });
  assert.deepEqual(dockLabel("paused", 2), { label: "Agent is paused", sub: "resume to let it continue" });
  assert.deepEqual(dockLabel("idle", 0), { label: "Agent is idle", sub: "0 tabs in the session" });
});

test("the top bar says connected, pairing, not paired or not connected", () => {
  assert.equal(connectionLabel("ready"), "Connected");
  assert.equal(connectionLabel("code"), "Pairing");
  assert.equal(connectionLabel("pairing"), "Pairing");
  assert.equal(connectionLabel("unpaired"), "Not paired");
  assert.equal(connectionLabel("connecting"), "Connecting");
  assert.equal(connectionLabel("authenticating"), "Connecting");
  for (const state of ["disconnected", "host_missing", "host_forbidden", "desktop_unavailable", "update_extension", "update_desktop", "failed"] as const) {
    assert.equal(connectionLabel(state), "Not connected", state);
  }
});

test("a site consent says Allow adds the site to the project and, for an address the agent built, to read the whole address", () => {
  const ask = consentCopy({ origin: "https://docs.example.org", address: null }, "speedwave");
  assert.equal(ask.host, "docs.example.org");
  assert.match(ask.body, /not on the site list of speedwave/);
  assert.match(ask.body, /adds it to that list in Speedwave Desktop/);
  assert.doesNotMatch(ask.body, /address/);
  assert.equal(ask.allow, "Allow and add to project");
  assert.equal(ask.deny, "Deny for this session");

  const built = consentCopy({ origin: "https://docs.example.org", address: "https://docs.example.org/search?q=x" }, "speedwave");
  assert.match(built.body, /not on the site list of speedwave/);
  assert.match(built.body, /The agent built the address below; it can carry data from the conversation\. Read it before you approve\./);
  assert.equal(built.allow, "Allow and add to project");
});

test("a consent for an unparsable origin shows the origin as it came", () => {
  assert.equal(consentCopy({ origin: "not an origin", address: null }, "p").host, "not an origin");
});

test("known error codes read as sentences with the code, unknown ones still show the code", () => {
  assert.equal(
    errorText("PAIRING_REVOKED"),
    "Speedwave Desktop removed the pairing with this browser. Pair again. (PAIRING_REVOKED)",
  );
  assert.equal(errorText("NO_PROJECT").endsWith("(NO_PROJECT)"), true);
  assert.equal(errorText("SOMETHING_NEW"), "Something went wrong (SOMETHING_NEW).");
  assert.equal(errorText(""), "Something went wrong ().");
});

test("the stop text names Chrome's Cancel bar or Speedwave Desktop by the cause, and acting at the act level", () => {
  assert.match(stopText("chrome_bar", "browse"), /Cancel was pressed on the browser's debugging bar/);
  assert.doesNotMatch(stopText("person", "browse"), /Cancel/);
  assert.equal(stopText(null, "view"), stopText("person", "view"));
  assert.equal(stopText("person", "browse"), "Paused. The agent cannot read the tabs until you resume.");
  assert.equal(stopText("person", "act"), "Paused. The agent cannot read or act in the tabs until you resume.");
  assert.equal(
    stopText("desktop", "act"),
    "Paused in Speedwave Desktop. The agent cannot read or act in the tabs until you resume here.",
  );
});

test("a history entry says denied by you, handed to you, or a short reason for its error code, with an icon tone to match", () => {
  assert.deepEqual([outcomeText("denied"), outcomeTone("denied")], ["denied by you", "no"]);
  assert.deepEqual([outcomeText("CONSENT_DENIED"), outcomeTone("CONSENT_DENIED")], ["denied by you", "no"]);
  assert.deepEqual([outcomeText("user_step"), outcomeTone("user_step")], ["handed to you", "you"]);
  assert.deepEqual([outcomeText("USER_STEP"), outcomeTone("USER_STEP")], ["handed to you", "you"]);
  assert.deepEqual([outcomeText("CONSENT_PENDING"), outcomeTone("CONSENT_PENDING")], ["waiting for your approval", "wait"]);
  assert.deepEqual([outcomeText("done"), outcomeTone("done")], ["done", "ok"]);
  assert.deepEqual([outcomeText("ACTION_FAILED"), outcomeTone("ACTION_FAILED")], ["action failed", "fail"]);
  assert.deepEqual([outcomeText("INTERNAL"), outcomeTone("INTERNAL")], ["failed (INTERNAL)", "fail"]);
});

test("the pill says the session works from screenshots only while a site does at the act level, with the actions shown or not", () => {
  const sites = ["https://euc-excel.officeapps.live.com"];
  assert.equal(screenshotPill({ level: "act", showActions: true, screenshotSites: sites }), "works from screenshots");
  assert.equal(screenshotPill({ level: "act", showActions: true, screenshotSites: [] }), null);
  assert.equal(screenshotPill({ level: "act", showActions: false, screenshotSites: sites }), "works from screenshots");
  assert.equal(screenshotPill({ level: "browse", showActions: true, screenshotSites: sites }), null);
});
