import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { activity } from "../src/panel/activity.ts";
import type { HistoryEntry } from "../src/shared/types.ts";
import { FakeElement, installFakeDocument } from "./support/fake-dom.ts";

const JIRA = "https://jira.example.com";
const AT_12_04 = new Date(2026, 11, 21, 12, 4, 9).getTime();

let timers: { run: () => void; ms: number }[];
let panel: ReturnType<typeof activity>;

beforeEach(() => {
  installFakeDocument();
  timers = [];
  panel = activity((run, ms) => timers.push({ run, ms }));
});

function entry(n: number, extra: Partial<HistoryEntry> = {}): HistoryEntry {
  return { session: "s1", text: `Clicking "Row ${n}"`, outcome: "done", count: 1, at: AT_12_04 + n * 60_000, origin: JIRA, ...extra };
}

function entries(count: number): HistoryEntry[] {
  return Array.from({ length: count }, (_, i) => entry(i + 1));
}

function node(): FakeElement {
  return panel.node as unknown as FakeElement;
}

function rows(): FakeElement[] {
  return node().one("act-list").elements;
}

function shownTexts(): string[] {
  return rows()
    .filter((r) => !r.hidden)
    .map((r) => r.one("what").textContent);
}

function button(label: RegExp): FakeElement {
  const found = node()
    .tags("button")
    .find((b) => label.test(b.textContent));
  assert.ok(found !== undefined, String(label));
  return found;
}

test("each entry shows its result, text, repeat count, time and site, newest first", () => {
  panel.show({ entries: [entry(0, { count: 3, text: "Reading the page" }), entry(1, { outcome: "TARGET_OBSCURED" }), entry(2, { outcome: "denied" })], now: null });
  const [denied, covered, read] = rows();
  assert.equal(denied?.one("what").textContent, 'Clicking "Row 2"');
  assert.equal(denied.one("note").textContent, "denied by you");
  assert.ok(denied.one("ic").hasClass("no"));
  assert.equal(covered?.one("note").textContent, "covered by another element");
  assert.ok(covered.one("ic").hasClass("fail"));
  assert.equal(read?.one("what").textContent, "Reading the page ×3");
  assert.equal(read.one("when").textContent, "12:04");
  assert.equal(read.one("domain").textContent, "example.com");
  assert.equal(read.all("note").length, 0);
  assert.ok(read.one("ic").hasClass("ok"));
  assert.equal(read.one("what").title, "Reading the page ×3");
  assert.equal(node().one("count").textContent, "3");
});

test("a step without a site shows no host, and a user step says it was handed to you", () => {
  panel.show({ entries: [entry(1, { text: "Listing tabs", origin: "" }), entry(2, { outcome: "user_step" })], now: null });
  const [step, list] = rows();
  assert.equal(step?.one("note").textContent, "handed to you");
  assert.ok(step.one("ic").hasClass("you"));
  assert.equal(list?.all("origin").length, 0);
});

test("the list shows the latest 5 and expands to every step", () => {
  panel.show({ entries: entries(12), now: null });
  assert.deepEqual(shownTexts(), [12, 11, 10, 9, 8].map((n) => `Clicking "Row ${n}"`));
  button(/^Show all 12 steps$/).click();
  assert.equal(shownTexts().length, 12);
  button(/^Show the latest 5$/).click();
  assert.equal(shownTexts().length, 5);
  panel.show({ entries: entries(5), now: null });
  assert.equal(node().one("more").hidden, true);
});

test("a new step is added on top without rebuilding the rows already shown, and is highlighted for 1.5 s", () => {
  panel.show({ entries: entries(3), now: null });
  const before = rows();
  panel.show({ entries: entries(4), now: null });
  const after = rows();
  assert.equal(after.length, 4);
  assert.deepEqual(after.slice(1), before);
  assert.equal(after[0]?.one("what").textContent, 'Clicking "Row 4"');
  assert.ok(after[0]?.hasClass("fresh"));
  assert.ok(before.every((r) => !r.hasClass("fresh")));
  assert.deepEqual(
    timers.map((t) => t.ms),
    [1_500],
  );
  timers[0]?.run();
  assert.ok(!after[0]?.hasClass("fresh"));
});

test("a repeat updates the count and the time of the newest row in place", () => {
  panel.show({ entries: entries(2), now: null });
  const [newest] = rows();
  panel.show({ entries: [entry(1), entry(2, { count: 2, at: AT_12_04 + 30 * 60_000 })], now: null });
  assert.equal(rows()[0], newest);
  assert.equal(newest?.one("what").textContent, 'Clicking "Row 2" ×2');
  assert.equal(newest.one("when").textContent, "12:34");
  assert.ok(newest.hasClass("fresh"));
});

test("at the 50-entry cap the oldest row leaves and the others stay", () => {
  panel.show({ entries: entries(50), now: null });
  const before = rows();
  const next = [...entries(51)].slice(1);
  panel.show({ entries: next, now: null });
  const after = rows();
  assert.equal(after.length, 50);
  assert.deepEqual(after.slice(1), before.slice(0, 49));
  assert.equal(after.at(-1)?.one("what").textContent, 'Clicking "Row 2"');
});

test("a history that does not continue the shown one is drawn again", () => {
  panel.show({ entries: entries(3), now: null });
  const before = rows();
  panel.show({ entries: [entry(9, { session: "s2" })], now: null });
  assert.equal(rows().length, 1);
  assert.ok(!before.includes(rows()[0] as FakeElement));
  assert.ok(!rows()[0]?.hasClass("fresh"));
  panel.show({ entries: [], now: null });
  assert.equal(rows().length, 0);
});

test("only the Now row is a live region, and it names the running action or the one waiting for approval", () => {
  panel.show({ entries: entries(2), now: { text: 'Typing 412 characters in "Description"', origin: JIRA, waiting: false } });
  const now = node().one("now-row");
  assert.equal(now.getAttribute("aria-live"), "polite");
  assert.equal(now.hidden, false);
  assert.equal(now.one("now-label").textContent, "Now");
  assert.match(now.textContent, /Typing 412 characters in "Description"/);
  const live = [node(), ...node().all("act-list"), ...rows()].filter((n) => n.getAttribute("aria-live") !== null);
  assert.deepEqual(live, []);
  panel.show({ entries: entries(2), now: { text: 'Clicking "Save"', origin: JIRA, waiting: true } });
  assert.equal(node().one("now-row").one("now-label").textContent, "Waiting for your approval");
  panel.show({ entries: entries(2), now: null });
  assert.equal(node().one("now-row").hidden, true);
});

test("Hide folds the activity away and Show brings it back", () => {
  panel.show({ entries: entries(2), now: null });
  const toggle = button(/^Hide$/);
  assert.equal(toggle.getAttribute("aria-expanded"), "true");
  toggle.click();
  assert.equal(node().one("act-body").hidden, true);
  assert.equal(toggle.textContent, "Show");
  assert.equal(toggle.getAttribute("aria-expanded"), "false");
  toggle.click();
  assert.equal(node().one("act-body").hidden, false);
});

test("before the first step the activity says where the steps appear", () => {
  panel.show({ entries: [], now: null });
  assert.equal(node().one("act-empty").hidden, false);
  panel.show({ entries: entries(1), now: null });
  assert.equal(node().one("act-empty").hidden, true);
});
