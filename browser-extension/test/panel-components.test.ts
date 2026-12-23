import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { beforeEach, test } from "node:test";
import { actionCard, offerCard, siteCard, stepCard, waitingSection } from "../src/panel/components.ts";
import type { ActionArgs, ConsentAnswer } from "../src/sw/protocol.ts";
import type { ActionRequest, ActionView, PointCrop, ShownCrop } from "../src/shared/types.ts";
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
  painted.length = 0;
  paints = true;
});

function request(action: ActionArgs, view: Partial<ActionView> = {}, taskAllowed = true, crop: PointCrop | null = null): ActionRequest {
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
    crop,
  };
}

const painted: { canvas: FakeElement; crop: ShownCrop }[] = [];
let paints = true;

const painter = (canvas: HTMLCanvasElement, crop: ShownCrop): Promise<boolean> => {
  painted.push({ canvas: canvas as unknown as FakeElement, crop });
  return Promise.resolve(paints);
};

function card(req: ActionRequest, project: string, answers: ConsentAnswer[] = [], place = { index: 1, total: 1 }): FakeElement {
  return actionCard(req, project, place, true, (answer) => answers.push(answer), painter) as unknown as FakeElement;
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
    assert.equal(node.one("request-label").textContent, "The agent asks to");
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

test("the stylesheet keeps the controls in a dock outside the scrolling body, the answer buttons stuck to the bottom and long values bounded", () => {
  const rule = (selector: string): string => {
    const match = new RegExp(`(^|\\n)${selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")} \\{([^}]*)\\}`).exec(CSS);
    assert.ok(match?.[2] !== undefined, selector);
    return match[2];
  };
  assert.match(rule(".panel"), /height: 100%;/);
  assert.match(rule(".body"), /overflow-y: auto;/);
  assert.match(rule(".body"), /overflow-x: hidden;/);
  assert.match(rule(".body"), /min-height: 0;/);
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
  assert.match(rule(".txt"), /min-width: 0;/);
  assert.match(rule(".btn.icon"), /flex: none;/);
  assert.match(rule("[hidden]"), /display: none !important;/);
});

test("the dock's sub-label hides below 340 px, and the new-step highlight lasts 1.5 s and stops under reduced motion", () => {
  assert.match(CSS, /@container \(max-width: 340px\) \{\s*\.dock-sub \{\s*display: none;/);
  assert.match(CSS, /\.act-list li\.fresh \{\s*animation: fresh 1\.5s/);
  assert.match(CSS, /@media \(prefers-reduced-motion: reduce\) \{[^@]*animation: none !important;/);
});

const CROP: ShownCrop = { image: "AAAA", width: 320, height: 200, dot: { x: 160, y: 50 } };
const POINT: ActionArgs = { click_point: { coordinate: [600, 40], click_count: 1, modifiers: [] } };

test("a point click shows the crop on a canvas with the dot, asks to check it and names the element under the dot", () => {
  const answers: ConsentAnswer[] = [];
  const node = card(request(POINT, { kind: "interact", name: "Grid" }, true, CROP), PROJECT_1, answers);
  assert.equal(node.one("request-label").textContent, "The agent asks to");
  assert.equal(node.one("verb").textContent, "Click the marked place");
  const [canvas] = node.tags("canvas");
  assert.ok(canvas?.hasClass("crop"));
  assert.deepEqual([(canvas as unknown as { width: number }).width, (canvas as unknown as { height: number }).height], [320, 200]);
  assert.equal(canvas?.getAttribute("role"), "img");
  assert.equal(canvas?.getAttribute("aria-label"), "Screenshot crop with the click point on Grid");
  assert.deepEqual(painted, [{ canvas, crop: CROP }]);
  assert.equal(node.one("crop-check").textContent, "Is the dot in the right place?");
  assert.deepEqual(
    node.tags("dt").map((d) => d.textContent),
    ["Under the dot"],
  );
  assert.equal(node.tags("dd")[0]?.textContent, "Grid");
  assert.deepEqual(buttons(node), ["Allow once", "Allow on this site until the task ends", "Deny"]);
  for (const b of node.tags("button")) {
    b.click();
  }
  assert.deepEqual(answers, ["once", "task", "deny"]);
});

test("a point click on an unnamed element says so under the dot", () => {
  const node = card(request(POINT, { kind: "interact", name: "" }, true, CROP), PROJECT_1);
  assert.equal(node.tags("canvas")[0]?.getAttribute("aria-label"), "Screenshot crop with the click point");
  assert.equal(node.tags("dd")[0]?.textContent, "Unnamed element");
});

test("without a crop the window says why and offers only Deny", () => {
  for (const [crop, text] of [
    [{ error: "SCREENSHOT_OUTDATED" }, "The page changed since the agent's screenshot. Deny, and the agent can take a new one."],
    [{ error: "TAB_NOT_VISIBLE" }, "The marked place cannot be shown here. Deny, and the agent can try again."],
  ] as const) {
    const node = card(request(POINT, { kind: "interact", name: "Grid" }, true, crop), PROJECT_1);
    assert.equal(node.tags("canvas").length, 0);
    assert.equal(node.one("crop-note").textContent, text);
    assert.deepEqual(buttons(node), ["Deny"]);
  }
  assert.deepEqual(painted, []);
});

test("a crop the panel cannot draw is replaced by the notice and the allow buttons turn off", async () => {
  paints = false;
  const node = card(request(POINT, { kind: "interact", name: "Grid" }, true, CROP), PROJECT_1);
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(node.tags("canvas").length, 0);
  assert.equal(node.one("crop-note").textContent, "The marked place cannot be shown here. Deny, and the agent can try again.");
  assert.deepEqual(
    node.tags("button").map((b) => [b.textContent, b.disabled]),
    [
      ["Allow once", true],
      ["Allow on this site until the task ends", true],
      ["Deny", false],
    ],
  );
});

test("typing to the focus shows the whole text and a chord how often it is pressed", () => {
  const typed = card(request({ type_focus: { text: TEXT_500 } }, { kind: "input", name: "" }), PROJECT_1);
  assert.equal(typed.one("typed-text").textContent, TEXT_500);
  assert.equal(typed.one("verb").textContent, "type 500 characters in the focused field");
  const chord = card(request({ press_chord: { key: "Tab", repeat: 12 } }, { kind: "interact", name: "" }), PROJECT_1);
  assert.equal(chord.one("verb").textContent, "press Tab 12 times");
  assert.equal(chord.tags("canvas").length, 0);
});

const EXCEL = "https://euc-excel.officeapps.live.com";
const SHAREPOINT = "https://speednetpl-my.sharepoint.com";

test("the offer to work from screenshots names the frame's site and the tab's site and answers only on a click", () => {
  const answers: boolean[] = [];
  const node = offerCard({ session: "s1", tab: "t1", origin: EXCEL, tabOrigin: SHAREPOINT }, true, (setUp) => answers.push(setUp)) as unknown as FakeElement;
  assert.equal(node.one("request-label").textContent, "The agent needs");
  assert.equal(node.one("request-action").textContent, "To work from screenshots here");
  assert.equal(node.one("offer-text").textContent, "The agent cannot read this spreadsheet as text.");
  assert.deepEqual(
    node.tags("dt").map((d) => d.textContent),
    ["Site", "In tab"],
  );
  assert.deepEqual(
    node.tags("dd").map((d) => d.textContent),
    [EXCEL, SHAREPOINT],
  );
  assert.deepEqual(buttons(node), ["Set up in Speedwave", "Not now"]);
  assert.equal(node.one("offer-note").textContent, "Nothing changes until you turn it on there.");
  assert.deepEqual(answers, []);
  for (const b of node.tags("button")) {
    b.click();
  }
  assert.deepEqual(answers, [true, false]);
});

test("the offer leaves out the tab's site when the canvas is in the tab's own document, and waits for the connection to set up", () => {
  const node = offerCard({ session: "s1", tab: "t1", origin: EXCEL, tabOrigin: EXCEL }, false, () => undefined) as unknown as FakeElement;
  assert.deepEqual(
    node.tags("dt").map((d) => d.textContent),
    ["Site"],
  );
  assert.deepEqual(
    node.tags("button").map((b) => [b.textContent, b.disabled]),
    [
      ["Set up in Speedwave", true],
      ["Not now", false],
    ],
  );
});
