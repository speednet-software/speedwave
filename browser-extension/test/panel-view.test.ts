import assert from "node:assert/strict";
import { test } from "node:test";
import { consentCopy, errorText, linkText, sessionSummary, stopText } from "../src/panel/view.ts";
import { LINK_STATES } from "../src/shared/types.ts";

test("every link state has a sentence and a missing host is not called an uninstalled Desktop", () => {
  for (const state of LINK_STATES) {
    assert.ok(linkText(state).length > 0, state);
  }
  assert.doesNotMatch(linkText("host_missing"), /not installed/);
  assert.match(linkText("host_missing"), /Turn on the Browser integration/);
});

test("the session summary names the project, the level and the site mode", () => {
  assert.equal(
    sessionSummary({ projectLabel: "speedwave", level: "browse", sites: { mode: "ask", rules: [] } }),
    "speedwave · Browse · asks about new sites",
  );
  assert.equal(
    sessionSummary({ projectLabel: "zażółć", level: "view", sites: { mode: "list", rules: ["https://example.com"] } }),
    "zażółć · View only · only sites on the list",
  );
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
  assert.match(stopText("chrome_bar", "browse"), /Cancel was pressed on Chrome's debugging bar/);
  assert.doesNotMatch(stopText("person", "browse"), /Cancel/);
  assert.equal(stopText(null, "view"), stopText("person", "view"));
  assert.equal(stopText("person", "browse"), "Paused. The agent cannot read the tabs until you resume.");
  assert.equal(stopText("person", "act"), "Paused. The agent cannot read or act in the tabs until you resume.");
  assert.equal(
    stopText("desktop", "act"),
    "Paused in Speedwave Desktop. The agent cannot read or act in the tabs until you resume here.",
  );
});
