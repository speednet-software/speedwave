import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { beforeEach, test } from "node:test";
import { actionCard, historyLines, nowLine, siteCard, stepCard, stepNotice, waitingSection } from "../src/panel/components.ts";
import type { ActionArgs, ConsentAnswer } from "../src/sw/protocol.ts";
import type { ActionRequest, ActionView, HistoryEntry } from "../src/shared/types.ts";
import { FakeElement, installFakeDocument } from "./support/fake-dom.ts";

const PROTOTYPE = readFileSync(new URL("../prototype/panel-states.html", import.meta.url), "utf8");
const CSS = readFileSync(new URL("../public/panel.css", import.meta.url), "utf8");

function sample(name: string): string {
  const match = new RegExp(`data-sample="${name}">\\s*<code\\s*>([\\s\\S]*?)</code\\s*>`).exec(PROTOTYPE);
  assert.ok(match?.[1] !== undefined, name);
  return match[1].replace(/\s+/g, " ").trim();
}

const TEXT_1 = sample("text-1");
const TEXT_500 = sample("text-500");
const WORD_200 = sample("word-200");
const ORIGIN_SHORT = sample("origin-short");
const ORIGIN_LONG = sample("origin-long");
const PROJECT_1 = sample("project-1");
const PROJECT_60 = sample("project-60");

beforeEach(() => {
  installFakeDocument();
});

function request(action: ActionArgs, view: Partial<ActionView> = {}, taskAllowed = true): ActionRequest {
  return {
    consentId: "k1",
    session: "s1",
    prepareId: "p1",
    tab: "t1",
    digest: "D".repeat(43),
    taskAllowed,
    view: {
      action,
      kind: "input",
      name: "Comment",
      topOrigin: ORIGIN_SHORT,
      frameOrigin: ORIGIN_SHORT,
      destinationOrigin: null,
      address: null,
      pageTitle: "Create issue - Ledger Core - Jira",
      row: "",
      fields: [],
      ...view,
    },
  };
}

function card(req: ActionRequest, project: string, answers: ConsentAnswer[] = [], place = { index: 1, total: 1 }): FakeElement {
  return actionCard(req, project, place, true, (answer) => answers.push(answer)) as unknown as FakeElement;
}

function buttons(node: FakeElement): string[] {
  return node.tags("button").map((b) => b.textContent);
}

test("the window shows the whole text to type in a scrolling frame for 1, 500 and a 200-character word", () => {
  for (const [text, origin, project] of [
    [TEXT_1, ORIGIN_SHORT, PROJECT_1],
    [TEXT_500, ORIGIN_SHORT, PROJECT_60],
    [WORD_200, ORIGIN_LONG, PROJECT_60],
  ] as const) {
    const node = card(request({ type: { element: "e1", text, replace: false } }, { topOrigin: origin, frameOrigin: origin }), project);
    assert.equal(node.one("typed-text").textContent, text);
    assert.equal(node.one("typed-text").tabIndex, 0);
    assert.equal(node.one("verb").textContent, `type ${[...text].length} character${text.length === 1 ? "" : "s"} in`);
    assert.equal(node.one("project").title, project);
    assert.equal(node.one("project").textContent, project);
    assert.equal(node.one("request-label").textContent, "Agent wants to:");
    assert.deepEqual(buttons(node), ["Allow once", "Allow on this site until the task ends", "Deny"]);
    assert.ok(node.one("decision").hasClass("decision"));
  }
});

test("a long element name stays on one line with its full text in the tooltip, and the site emphasises the registrable domain", () => {
  const node = card(
    request({ click: { element: "e1", button: "left", click_count: 1 } }, { kind: "interact", name: WORD_200, topOrigin: ORIGIN_LONG, frameOrigin: ORIGIN_LONG }),
    PROJECT_60,
  );
  const name = node.one("one-line");
  assert.equal(name.title, WORD_200);
  assert.equal(name.textContent, `"${WORD_200}"`);
  assert.equal(node.one("domain").textContent, "example.co.uk");
  assert.equal(node.one("sub").textContent, "ci-runner-eu-west-1-preview-environment-feature-branch-12345.internal.apps.jira.");
  assert.equal(node.one("origin").textContent, ORIGIN_LONG);
  assert.equal(node.all("typed-text").length, 0);
});

test("a delete shows the page and the row, and never offers allowing until the task ends", () => {
  const node = card(
    request({ click: { element: "e1", button: "left", click_count: 1 } }, { kind: "delete", name: "Delete comment", row: TEXT_500, pageTitle: WORD_200 }, false),
    PROJECT_60,
  );
  assert.equal(node.one("verb").textContent, "delete with");
  assert.deepEqual(buttons(node), ["Allow once", "Deny"]);
  const [page, row] = node.tags("dd");
  assert.ok(page?.hasClass("one-line"));
  assert.equal(page?.title, WORD_200);
  assert.ok(row?.hasClass("two-lines"));
  assert.equal(row?.title, TEXT_500);
  assert.deepEqual(
    node.tags("dt").map((d) => d.textContent),
    ["Page", "Row"],
  );
});

test("no task button when Desktop does not offer it", () => {
  const node = card(request({ type: { element: "e1", text: TEXT_1, replace: false } }, {}, false), PROJECT_1);
  assert.deepEqual(buttons(node), ["Allow once", "Deny"]);
});

test("a submit lists the form's fields with their lengths and never their values", () => {
  const node = card(
    request(
      { click: { element: "e1", button: "left", click_count: 1 } },
      {
        kind: "submit",
        name: "Create issue",
        fields: [
          { name: "Summary", length: 42 },
          { name: WORD_200, length: 1 },
          { name: "", length: 0 },
        ],
      },
    ),
    PROJECT_60,
  );
  assert.equal(node.one("verb").textContent, "submit the form with");
  const items = node.one("fields").tags("li");
  assert.deepEqual(
    items.map((li) => li.children.map((c) => (typeof c === "string" ? c : [c.textContent, c.title]))),
    [
      [
        ["Summary", "Summary"],
        ["42 characters", ""],
      ],
      [
        [WORD_200, WORD_200],
        ["1 character", ""],
      ],
      [
        ["Unnamed field", ""],
        ["0 characters", ""],
      ],
    ],
  );
});

test("an upload names each file with its size and its full path in the tooltip", () => {
  const word = WORD_200.replaceAll("/", "_");
  const long = `/Users/me/project/docs/${word}.csv`;
  const node = card(
    request(
      {
        upload: {
          element: "e5",
          files: [
            { path: "/Users/me/project/docs/report.pdf", bytes: 52_311 },
            { path: long, bytes: 10_276_045 },
            { path: "C:\\work\\a.txt", bytes: 3 },
          ],
        },
      },
      { kind: "upload", name: "Attachment" },
    ),
    PROJECT_1,
  );
  assert.equal(node.one("verb").textContent, "upload 3 files to");
  assert.deepEqual(
    node.one("fields").tags("li").map((li) => li.children.map((c) => (typeof c === "string" ? c : [c.textContent, c.title]))),
    [
      [
        ["report.pdf", "/Users/me/project/docs/report.pdf"],
        ["51 KB", ""],
      ],
      [
        [`${word}.csv`, long],
        ["9.8 MB", ""],
      ],
      [
        ["a.txt", "C:\\work\\a.txt"],
        ["3 bytes", ""],
      ],
    ],
  );
});

test("an address the agent opens is shown whole, and a frame or destination of another site is named", () => {
  const address = `https://docs.example.org/${WORD_200}`;
  const node = card(
    request({ navigate: { url: address, link: null, history: null } }, { kind: "navigate", name: "", address, destinationOrigin: "https://docs.example.org" }),
    PROJECT_1,
  );
  assert.equal(node.one("typed-text").textContent, address);
  assert.deepEqual(
    node.all("request-where").map((p) => p.textContent),
    [`Site: ${ORIGIN_SHORT} · Project: ${PROJECT_1}`, "Goes to: https://docs.example.org"],
  );
  const framed = card(request({ type: { element: "e1", text: "x", replace: false } }, { frameOrigin: "https://forms.example.net" }), PROJECT_1);
  assert.deepEqual(
    framed.all("request-where").map((p) => p.textContent),
    [`Site: ${ORIGIN_SHORT} · Project: ${PROJECT_1}`, "In a frame of: https://forms.example.net"],
  );
});

test("each button answers with its own answer", () => {
  const answers: ConsentAnswer[] = [];
  const node = card(request({ type: { element: "e1", text: TEXT_1, replace: false } }), PROJECT_1, answers);
  for (const b of node.tags("button")) {
    b.click();
  }
  assert.deepEqual(answers, ["once", "task", "deny"]);
});

test("the queue shows the position on the first request and how many wait after it", () => {
  const first = card(request({ type: { element: "e1", text: TEXT_1, replace: false } }), PROJECT_1, [], { index: 1, total: 3 });
  assert.equal(first.one("pill").textContent, "1 of 3");
  const section = waitingSection(first as unknown as HTMLElement, 3) as unknown as FakeElement;
  assert.equal(section.tags("h2")[0]?.textContent, "Waiting for your decision");
  assert.equal(section.one("queue-more").textContent, "2 more requests wait after this one.");
  assert.equal((waitingSection(first as unknown as HTMLElement, 2) as unknown as FakeElement).one("queue-more").textContent, "1 more request waits after this one.");
  const alone = card(request({ type: { element: "e1", text: TEXT_1, replace: false } }), PROJECT_1);
  assert.equal(alone.all("pill").length, 0);
  assert.equal((waitingSection(alone as unknown as HTMLElement, 1) as unknown as FakeElement).all("queue-more").length, 0);
});

test("a site consent in the queue emphasises the registrable domain and keeps its own buttons", () => {
  const decided: boolean[] = [];
  const node = siteCard({ origin: ORIGIN_LONG, address: null }, PROJECT_60, { index: 2, total: 2 }, true, (allow) =>
    decided.push(allow),
  ) as unknown as FakeElement;
  assert.equal(node.one("consent-host").textContent, "ci-runner-eu-west-1-preview-environment-feature-branch-12345.internal.apps.jira.example.co.uk");
  assert.equal(node.one("domain").textContent, "example.co.uk");
  assert.equal(node.one("pill").textContent, "2 of 2");
  assert.deepEqual(buttons(node), ["Allow and add to project", "Deny for this session"]);
  assert.equal(node.all("typed-text").length, 0);
  for (const b of node.tags("button")) {
    b.click();
  }
  assert.deepEqual(decided, [true, false]);
});

test("a site consent for an address the agent built shows the whole address", () => {
  const address = `${ORIGIN_LONG}/search?q=${WORD_200}`;
  const node = siteCard({ origin: ORIGIN_LONG, address }, PROJECT_60, { index: 1, total: 1 }, true, () => undefined) as unknown as FakeElement;
  assert.equal(node.one("typed-text").textContent, address);
  assert.equal(node.one("typed-caption").textContent, "Address:");
});

test("the user step says whose step it is, the site and the tab title on one line", () => {
  const node = stepCard({ session: "s1", tab: "t1", step: "show_password", origin: ORIGIN_LONG }, WORD_200) as unknown as FakeElement;
  assert.equal(node.tags("strong")[0]?.textContent, "This step is yours: showing a password.");
  assert.match(node.textContent, /This step is yours: showing a password\. Do it in the tab, then tell the agent to continue\./);
  assert.equal(node.one("domain").textContent, "example.co.uk");
  const tab = node.one("one-line");
  assert.equal(tab.title, WORD_200);
  assert.equal(tab.textContent, `Tab: ${WORD_200}`);
  assert.equal(node.tags("button").length, 0);
});

test("the dock's step notice is one line naming the step, with the whole sentence in the tooltip", () => {
  const node = stepNotice({ session: "s1", tab: "t1", step: "password", origin: ORIGIN_LONG }) as unknown as FakeElement;
  assert.ok(node.hasClass("one-line") && node.hasClass("step-note"));
  assert.equal(node.tags("strong")[0]?.textContent, "This step is yours: signing in.");
  assert.equal(node.title, "This step is yours: signing in. Do it in the tab, then tell the agent to continue.");
  assert.equal(node.textContent, node.title);
});

test("the action description is at most two lines with the full text in the tooltip and no typed text", () => {
  const typing = nowLine(request({ type: { element: "e1", text: TEXT_500, replace: false } }, { name: WORD_200 }).view) as unknown as FakeElement;
  assert.ok(typing.hasClass("two-lines") && typing.hasClass("now"));
  assert.equal(typing.textContent, `Typing 500 characters in "${WORD_200}"`);
  assert.equal(typing.title, typing.textContent);
  assert.doesNotMatch(typing.textContent, /Reviewed the migration/);
});

function entry(text: string, outcome: HistoryEntry["outcome"], count = 1): HistoryEntry {
  return { session: "s1", text, outcome, count };
}

test("each history entry is one line with its result, a repeat count and the whole text in the tooltip", () => {
  const rows = historyLines(
    [entry("Reading the page", "done", 3), entry(`Clicking "${WORD_200}" in ${ORIGIN_LONG}`, "TARGET_OBSCURED")],
    false,
  ) as unknown as FakeElement[];
  assert.equal(rows.length, 2);
  const [reads, click] = rows;
  assert.ok(reads?.hasClass("history-entry") && reads.hasClass("small") && reads.hasClass("muted"));
  assert.equal(reads.one("one-line").textContent, "Reading the page ×3");
  assert.equal(reads.one("history-outcome").textContent, "done");
  assert.equal(reads.title, "Reading the page ×3 · done");
  assert.equal(click?.one("one-line").textContent, `Clicking "${WORD_200}" in ${ORIGIN_LONG}`);
  assert.equal(click.one("history-outcome").textContent, "covered by another element");
  assert.equal(click.title, `Clicking "${WORD_200}" in ${ORIGIN_LONG} · covered by another element`);
});

test("a history entry says denied, you do it, or a short reason for its error code", () => {
  const outcome = (o: HistoryEntry["outcome"]): string =>
    (historyLines([entry('Clicking "Save changes"', o)], false)[0] as unknown as FakeElement).one("history-outcome").textContent;
  assert.equal(outcome("denied"), "denied");
  assert.equal(outcome("CONSENT_DENIED"), "denied");
  assert.equal(outcome("user_step"), "you do it");
  assert.equal(outcome("USER_STEP"), "you do it");
  assert.equal(outcome("CONSENT_PENDING"), "waiting for your approval");
  assert.equal(outcome("INTERNAL"), "failed (INTERNAL)");
});

test("the history collapses while a consent window waits, so its buttons and Stop fit the narrowest panel", () => {
  assert.deepEqual(historyLines([entry("Reading the page", "done"), entry("Listing tabs", "done")], true), []);
  assert.deepEqual(historyLines([], false), []);
});

test("the stylesheet keeps Stop in a dock outside the scrolling body, the answer buttons stuck to the bottom and long values bounded", () => {
  const rule = (selector: string): string => {
    const match = new RegExp(`(^|\\n)${selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")} \\{([^}]*)\\}`).exec(CSS);
    assert.ok(match?.[2] !== undefined, selector);
    return match[2];
  };
  assert.match(rule(".panel"), /height: 100%;/);
  assert.match(rule(".panel-body"), /overflow-y: auto;/);
  assert.match(rule(".panel-body"), /min-height: 0;/);
  assert.match(rule(".dock"), /flex: none;/);
  assert.match(rule(".decision"), /position: sticky;/);
  assert.match(rule(".decision"), /bottom: 0;/);
  assert.match(rule(".decision"), /flex-direction: column;/);
  assert.match(rule(".typed-text"), /max-height: 6\.5em;/);
  assert.match(rule(".typed-text"), /overflow-wrap: anywhere;/);
  assert.match(rule(".fields"), /max-height: 6em;/);
  assert.match(rule(".one-line"), /text-overflow: ellipsis;/);
  assert.match(rule(".two-lines"), /-webkit-line-clamp: 2;/);
  assert.match(rule(".origin"), /overflow-wrap: anywhere;/);
  assert.match(rule(".history-entry"), /display: flex;/);
  assert.match(rule(".history-outcome"), /flex: none;/);
});
