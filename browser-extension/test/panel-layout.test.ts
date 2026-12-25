import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { dock, expiryText, noSession, pairingCode, pairingSteps, statusStrip, tabsSection, topBar } from "../src/panel/layout.ts";
import type { SessionTab } from "../src/shared/types.ts";
import { FakeElement, installFakeDocument } from "./support/fake-dom.ts";

const WORD_200 = "x".repeat(200);

beforeEach(() => {
  installFakeDocument();
});

function fake(node: HTMLElement): FakeElement {
  return node as unknown as FakeElement;
}

function buttons(node: FakeElement): string[] {
  return node.tags("button").map((b) => b.textContent);
}

function byText(node: FakeElement, label: string): FakeElement {
  const found = node.tags("button").find((b) => b.textContent === label);
  assert.ok(found !== undefined, label);
  return found;
}

function tab(extra: Partial<SessionTab> = {}): SessionTab {
  return {
    ref: "t1",
    tabId: 7,
    origin: "https://ci.apps.jira.example.co.uk",
    title: WORD_200,
    paused: false,
    blocker: null,
    originUnconfirmed: false,
    heldOrigin: null,
    openedByAgent: false,
    links: [],
    elements: [],
    nextElement: 1,
    passwordFields: [],
    ...extra,
  };
}

const NO_ACTIONS = { pause: () => undefined, resume: () => undefined, askEnd: () => undefined, cancelEnd: () => undefined, end: () => undefined };

test("the dock holds the state label and the controls only, with the tab count in the sub-label", () => {
  const node = fake(dock({ state: "working", tabs: 2, confirming: false, message: null }, NO_ACTIONS));
  assert.equal(node.one("dock-label").tags("b")[0]?.textContent, "Agent is working");
  assert.equal(node.one("dock-sub").textContent, "in 2 tabs");
  assert.deepEqual(buttons(node), ["Pause", "End session"]);
  assert.equal(node.all("act-list").length + node.all("now-row").length + node.all("activity").length, 0);
  const paused = fake(dock({ state: "paused", tabs: 2, confirming: false, message: null }, NO_ACTIONS));
  assert.deepEqual(buttons(paused), ["Resume", "End session"]);
  assert.ok(byText(paused, "Resume").hasClass("primary"));
});

test("End session asks inline first, and only the confirmation ends the session", () => {
  const calls: string[] = [];
  const actions = {
    pause: () => calls.push("pause"),
    resume: () => calls.push("resume"),
    askEnd: () => calls.push("ask"),
    cancelEnd: () => calls.push("cancel"),
    end: () => calls.push("end"),
  };
  byText(fake(dock({ state: "working", tabs: 1, confirming: false, message: null }, actions)), "End session").click();
  assert.deepEqual(calls, ["ask"]);
  const asking = fake(dock({ state: "working", tabs: 1, confirming: true, message: null }, actions));
  const confirm = asking.one("confirm-end");
  assert.equal(confirm.getAttribute("role"), "alertdialog");
  assert.equal(confirm.getAttribute("aria-labelledby"), "end-question");
  assert.equal(
    confirm.textContent.replace(/\s+/g, " ").trim().split("End session")[0]?.trim(),
    "End the session? The agent loses access to these tabs. The tabs stay open and leave the Speedwave group.",
  );
  assert.deepEqual(buttons(asking), ["End session", "Cancel"]);
  assert.ok(byText(asking, "End session").hasClass("danger"));
  byText(asking, "Cancel").click();
  byText(asking, "End session").click();
  assert.deepEqual(calls, ["ask", "cancel", "end"]);
});

test("a flash shows in the dock as a status line, an error as an error", () => {
  const ok = fake(dock({ state: "idle", tabs: 1, confirming: false, message: { text: "Resumed.", error: false } }, NO_ACTIONS));
  assert.equal(ok.one("toast").textContent, "Resumed.");
  assert.equal(ok.one("toast").getAttribute("role"), "status");
  const bad = fake(dock({ state: "idle", tabs: 1, confirming: false, message: { text: "No answer from the extension", error: true } }, NO_ACTIONS));
  assert.ok(bad.one("toast").hasClass("error"));
});

test("each agent tab has a letter, a title cut on one line, its site and a remove button named after the tab", () => {
  const removed: number[] = [];
  const node = fake(
    tabsSection([tab(), tab({ tabId: 8, title: "", origin: "http://localhost:3000", paused: true })], "speedwave-dev", true, {
      remove: (id) => removed.push(id),
      add: () => undefined,
    }),
  );
  assert.equal(node.one("count").textContent, "2");
  const [first, second] = node.one("tabs").elements;
  assert.equal(first?.one("fav").textContent, "e");
  assert.ok(first?.one("title").hasClass("one-line"));
  assert.equal(first?.one("title").title, WORD_200);
  assert.equal(first?.one("domain").textContent, "example.co.uk");
  const remove = first?.tags("button")[0];
  assert.equal(remove?.getAttribute("aria-label"), `Remove ${WORD_200} from the session`);
  remove?.click();
  assert.equal(second?.one("title").textContent, "http://localhost:3000");
  assert.equal(second?.one("warn").textContent, "Paused by another extension");
  second?.tags("button")[0]?.click();
  assert.deepEqual(removed, [7, 8]);
  assert.equal(buttons(node).at(-1), "Add this tab");
});

test("without tabs the section says how to add one, and Add this tab is off when not ready", () => {
  const node = fake(tabsSection([], "speedwave-dev", false, { remove: () => undefined, add: () => undefined }));
  assert.equal(node.one("tabs-empty").textContent, "Add tabs to the Speedwave: speedwave-dev session.");
  assert.equal(byText(node, "Add this tab").disabled, true);
});

test("the top bar shows the logo, the connection and the project", () => {
  const node = fake(topBar("Connected", true, "speedwave-dev"));
  assert.equal(node.one("brand").textContent, "Speedwave");
  assert.equal(node.tags("svg").length, 1);
  assert.equal(node.one("conn").textContent, "Connected");
  assert.ok(node.one("dot").hasClass("green"));
  assert.equal(node.one("project").textContent, "speedwave-dev");
  const offline = fake(topBar("Not paired", false, null));
  assert.equal(offline.all("project").length, 0);
  assert.ok(!offline.one("dot").hasClass("green"));
});

test("the status strip names the state and is not a live region", () => {
  const node = fake(statusStrip("waiting", ["Browse and act", "asks about new sites"], null));
  assert.equal(node.one("state").textContent, "Waiting for you");
  assert.ok(node.one("state").hasClass("waiting"));
  assert.deepEqual(
    node.all("pill").map((p) => p.textContent),
    ["Browse and act", "asks about new sites"],
  );
  assert.equal(node.getAttribute("role"), null);
  assert.equal(node.getAttribute("aria-live"), null);
});

test("the status strip marks a session that works from screenshots with an amber pill after the others", () => {
  const node = fake(statusStrip("working", ["Browse and act", "Careful"], "works from screenshots"));
  assert.deepEqual(
    node.all("pill").map((p) => [p.textContent, p.hasClass("amber")]),
    [
      ["Browse and act", false],
      ["Careful", false],
      ["works from screenshots", true],
    ],
  );
});

test("an unpaired panel lists the three pairing steps and pairs on click", () => {
  let paired = 0;
  const node = fake(pairingSteps(null, () => paired++));
  assert.equal(node.tags("h3")[0]?.textContent, "Connect this browser to Speedwave");
  assert.deepEqual(
    node.tags("li").map((li) => li.textContent),
    [
      "In Speedwave Desktop open Browser, and choose Pair a browser.",
      "Click Pair with Speedwave Desktop below.",
      "Type the code this panel shows into Speedwave Desktop.",
    ],
  );
  byText(node, "Pair with Speedwave Desktop").click();
  assert.equal(paired, 1);
  assert.match(fake(pairingSteps("PAIRING_NOT_STARTED", () => undefined)).one("error").textContent, /Start the pairing in Speedwave Desktop first/);
});

test("the pairing code is split in two groups and read out digit by digit", () => {
  const node = fake(pairingCode({ code: "482913", remainingMs: 102_000 }, () => undefined));
  assert.equal(node.one("code").textContent, "482 913");
  assert.equal(node.one("code").getAttribute("aria-label"), "Pairing code 4 8 2 9 1 3");
});

test("the pairing code shows how long it stays valid and a Cancel button that cancels the pairing", () => {
  let cancelled = 0;
  const node = fake(pairingCode({ code: "482913", remainingMs: 102_400 }, () => cancelled++));
  assert.equal(node.one("expiry").textContent, "expires in 1:43");
  byText(node, "Cancel pairing").click();
  assert.equal(cancelled, 1);
});

test("the validity of a pairing code reads as minutes and seconds and as expired at the end", () => {
  assert.equal(expiryText(120_000), "expires in 2:00");
  assert.equal(expiryText(9_001), "expires in 0:10");
  assert.equal(expiryText(500), "expires in 0:01");
  assert.equal(expiryText(0), "expired");
  assert.equal(expiryText(-5_000), "expired");
});

test("with no session the panel offers to add this tab to the active project, or says why it cannot", () => {
  let added = 0;
  const node = fake(noSession({ project: "speedwave-dev", waiting: false, refusal: null }, () => added++));
  assert.equal(node.tags("h3")[0]?.textContent, "No session");
  byText(node, "Add this tab to speedwave-dev").click();
  assert.equal(added, 1);
  const refused = fake(noSession({ project: null, waiting: false, refusal: "No project in Speedwave Desktop has the browser integration on." }, () => undefined));
  assert.equal(byText(refused, "Add this tab").disabled, true);
  assert.match(refused.textContent, /No project in Speedwave Desktop has the browser integration on\./);
  const waiting = fake(noSession({ project: "speedwave-dev", waiting: true, refusal: null }, () => undefined));
  assert.equal(waiting.tags("h3")[0]?.textContent, "Waiting for Speedwave Desktop to open a session");
  assert.equal(byText(waiting, "Add this tab to speedwave-dev").disabled, true);
});
