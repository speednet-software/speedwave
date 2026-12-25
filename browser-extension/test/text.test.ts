import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { SECRET_MARKER } from "../src/sw/secrets.ts";
import { ElementBook } from "../src/sw/elements.ts";
import { extractPage, mainDocumentOrigin, type FrameCapture } from "../src/sw/text.ts";
import { domSnapshot } from "./support/dom.ts";
import { ADVERSARIAL_BUDGET_MS, ADVERSARIAL_TEXTS, elapsedMs } from "./support/adversarial.ts";

function fixture(name: string): unknown {
  return JSON.parse(readFileSync(new URL(`./data/${name}.json`, import.meta.url), "utf8"));
}

const sample = fixture("domsnapshot-sample");
const page = fixture("snapshot-page");
const child = fixture("snapshot-child");
const foreign = fixture("snapshot-foreign");
const ADS = new Set(["AD1"]);

function tab(snapshot: unknown): FrameCapture {
  return { snapshot, url: null };
}

const PAGE_TEXT = [
  "# Title here",
  "- [Home](#e101)",
  "- Plain item",
  "Read [the docs](#e103) now.",
  "anchor text",
  "nested",
  "line1",
  "line2",
  "a b",
  "[Frame 1: https://example.com]",
  "Srcdoc text [srcdoc link](#f1e201)",
].join("\n");

const PAGE_SKIPPED = [
  { origin: "https://sub.example.com", reason: "origin_not_allowed" },
  { origin: "https://sub.example.com", reason: "origin_not_allowed" },
  { origin: "https://example.com", reason: "ad" },
  { origin: null, reason: "origin_not_allowed" },
];

test("the main document gives headings, list items and links with element references, same-origin frames follow with frame references", () => {
  assert.deepEqual(extractPage([tab(page)], ADS), {
    origin: "https://example.com",
    text: PAGE_TEXT,
    skippedFrames: PAGE_SKIPPED,
    links: [101, 103],
    frameOrigins: [],
    passwords: [],
  });
});

test("frames of origins the sites policy allows are read too, and only links of the tab's main document are recorded", () => {
  const captures: FrameCapture[] = [tab(page), { snapshot: child, url: null }, { snapshot: foreign, url: null }];
  const allowed = new Set(["https://sub.example.com", "https://other.example"]);
  const extract = extractPage(captures, ADS, (origin) => allowed.has(origin));
  assert.match(extract.text, /\[Frame \d: https:\/\/sub\.example\.com\]\nSECRET-SUBDOMAIN/);
  assert.match(extract.text, /SECRET-BLANK-IN-SUBDOMAIN/);
  assert.doesNotMatch(extract.text, /evil/);
  assert.deepEqual(
    extract.skippedFrames.map((f) => f.origin),
    ["https://example.com", null, "https://evil.example"],
  );
  assert.deepEqual(extract.links, [101, 103]);
});

test("about:srcdoc and about:blank take the origin of the document holding their frame element", () => {
  const skipped = extractPage([tab(page)], ADS).skippedFrames;
  assert.deepEqual(skipped[1], { origin: "https://sub.example.com", reason: "origin_not_allowed" });
  assert.match(extractPage([tab(page)], ADS).text, /Srcdoc text/);
});

test("an ad frame is skipped as ad even on the allowed origin; without the ad mark it is read", () => {
  assert.doesNotMatch(extractPage([tab(page)], ADS).text, /SECRET-AD/);
  assert.match(extractPage([tab(page)], new Set()).text, /\[Frame 2: https:\/\/example\.com\]\nSECRET-AD/);
});

test("child sessions are read by their own document origin, with references that name the frame", () => {
  const captures: FrameCapture[] = [
    tab(page),
    { snapshot: child, url: "https://example.com/attach-url" },
    { snapshot: foreign, url: "https://example.com/attach-url-is-not-trusted" },
    { snapshot: null, url: "https://down.example/x?token=1" },
    { snapshot: null, url: "about:blank" },
  ];
  assert.deepEqual(extractPage(captures, ADS), {
    origin: "https://example.com",
    text: `${PAGE_TEXT}\n[Frame 2: https://example.com]\n## Child heading\n[child link](#f2e7)`,
    skippedFrames: [
      ...PAGE_SKIPPED,
      { origin: "https://other.example", reason: "origin_not_allowed" },
      { origin: "https://evil.example", reason: "origin_not_allowed" },
      { origin: "https://down.example", reason: "unavailable" },
      { origin: null, reason: "unavailable" },
    ],
    links: [101, 103],
    frameOrigins: [],
    passwords: [],
  });
});

test("no input value, script, style, hidden node, attribute, href, foreign-extension node or skipped frame reaches the text", () => {
  const captures: FrameCapture[] = [tab(page), { snapshot: child, url: null }, { snapshot: foreign, url: null }];
  const text = extractPage(captures, ADS).text;
  assert.doesNotMatch(text, /SECRET|HREF|token|\/home|\/doc/);
  const old = extractPage([tab(sample)], new Set()).text;
  assert.doesNotMatch(old, /SECRET|color: red|\?q=1/);
});

test("the sample snapshot keeps its text, now with the heading marked and the frame labelled", () => {
  assert.deepEqual(extractPage([tab(sample)], new Set()), {
    origin: "https://example.com",
    text: "# Visible heading\nParagraph with spaces\n[Frame 1: https://example.com]\nSame-origin frame text",
    skippedFrames: [{ origin: "https://ads.other.example", reason: "origin_not_allowed" }],
    links: [],
    frameOrigins: [],
    passwords: [":13"],
  });
});

function textSnapshot(text: string): unknown {
  return {
    strings: ["https://example.com/", "#document", "BODY", "#text", text],
    documents: [
      {
        documentURL: 0,
        nodes: { parentIndex: [-1, 0, 1], nodeType: [9, 1, 3], nodeName: [1, 2, 3], nodeValue: [-1, -1, 4] },
        layout: { nodeIndex: [0, 1, 2] },
      },
    ],
  };
}

test("replaces a lone surrogate in the page text with U+FFFD", () => {
  assert.equal(extractPage([tab(textSnapshot("a\ud800b \udc00c \u{1F600}"))], new Set()).text, "a�b �c \u{1F600}");
});

for (const [name, text] of ADVERSARIAL_TEXTS) {
  test(`a page of 512 KB crafted "${name}" text is extracted within the time budget`, () => {
    let result = "";
    const ms = elapsedMs(() => {
      result = extractPage([tab(textSnapshot(text))], new Set()).text;
    });
    assert.equal(result, text);
    assert.ok(ms < ADVERSARIAL_BUDGET_MS, `${ms.toFixed(0)} ms`);
  });
}

test("a main snapshot of an unexpected shape throws; a child one counts as unavailable", () => {
  assert.throws(() => extractPage([tab({ documents: "x" })], new Set()));
  assert.deepEqual(extractPage([tab({ strings: [], documents: [] })], new Set()), { origin: null, text: "", skippedFrames: [], links: [], frameOrigins: [], passwords: [] });
  const withBadChild = extractPage([tab(textSnapshot("x")), { snapshot: { documents: 1 }, url: "https://a.example/" }], new Set());
  assert.deepEqual(withBadChild.skippedFrames, [{ origin: "https://a.example", reason: "unavailable" }]);
});

test("a main document without a web origin gives a null origin", () => {
  const snapshot = textSnapshot("x") as { strings: string[] };
  snapshot.strings[0] = "chrome://settings/";
  assert.equal(extractPage([tab(snapshot)], new Set()).origin, null);
});

type Tree = string | [string, ...Tree[]];

function treeSnapshot(body: Tree): unknown {
  const strings = ["https://example.com/", "#document", "#text"];
  const parentIndex = [-1];
  const nodeType = [9];
  const nodeName = [1];
  const nodeValue = [-1];
  const attributes: number[][] = [[]];
  const add = (node: Tree, parent: number): void => {
    const index = nodeType.length;
    parentIndex.push(parent);
    if (typeof node === "string") {
      strings.push(node);
      nodeType.push(3);
      nodeName.push(2);
      nodeValue.push(strings.length - 1);
      attributes.push([]);
      return;
    }
    const [name, ...children] = node;
    strings.push(name);
    nodeType.push(1);
    nodeName.push(strings.length - 1);
    nodeValue.push(-1);
    strings.push("href", "/x");
    attributes.push(name === "A" ? [strings.length - 2, strings.length - 1] : []);
    children.forEach((child) => add(child, index));
  };
  add(body, 0);
  return {
    strings,
    documents: [
      {
        documentURL: 0,
        nodes: { parentIndex, nodeType, nodeName, nodeValue, attributes, backendNodeId: nodeType.map((_, i) => i) },
        layout: { nodeIndex: nodeType.map((_, i) => i) },
      },
    ],
  };
}

function textOf(body: Tree): string {
  return extractPage([tab(treeSnapshot(body))], new Set()).text;
}

test("adjacent inline text nodes join without a separator, as the browser renders them", () => {
  assert.equal(textOf(["BODY", ["P", ["SPAN", "foo"], ["SPAN", "bar"]]]), "foobar");
  assert.equal(textOf(["BODY", ["P", "foo ", ["B", "bar"], " baz"]]), "foo bar baz");
  assert.equal(textOf(["BODY", ["P", "one", ["BR"], "two"], ["DIV", "three"]]), "one\ntwo\nthree");
});

test("a token split across two or three inline elements is redacted", () => {
  const two = textOf(["BODY", ["PRE", "key ", ["SPAN", "ghp_"], ["SPAN", "A1b2C3d4E5f6G7h8I9j0"], " end"]]);
  assert.equal(two, `key ${SECRET_MARKER} end`);
  const three = textOf(["BODY", ["P", ["CODE", ["SPAN", "sk-"], ["SPAN", "proj_ABCDEFGHIJ"], ["SPAN", "-1234567"]]]]);
  assert.equal(three, SECRET_MARKER);
});

test("table cells in a row stay separated by one space, rows by a line", () => {
  const table: Tree = ["TABLE", ["TBODY", ["TR", ["TH", "a"], ["TH", "b"]], ["TR", ["TD", "1"], ["TD", ["SPAN", "2"]]]]];
  assert.equal(textOf(["BODY", table]), "a b\n1 2");
});

test("a secret right after another inline element ending in a letter is redacted", () => {
  const label = textOf(["BODY", ["DIV", ["SPAN", "API key"], ["CODE", "sk-proj_ABCDEFGHIJKLMNOPQRSTUV"]]]);
  assert.equal(label, `API key${SECRET_MARKER}`);
  const button = textOf(["BODY", ["P", ["BUTTON", "Copy"], ["CODE", "ghp_A1b2C3d4E5f6G7h8I9j0"]]]);
  assert.equal(button, `Copy${SECRET_MARKER}`);
  const digit = textOf(["BODY", ["P", ["SPAN", "v2"], ["SPAN", "AKIAABCDEFGHIJ012345"], " end"]]);
  assert.equal(digit, `v2${SECRET_MARKER} end`);
});

test("a prefix glued to a word inside one text node stays, element boundaries leave no trace in the text", () => {
  assert.equal(textOf(["BODY", ["P", ["SPAN", "x"], "yghp_A1b2C3d4E5f6G7h8I9j0"]]), "xyghp_A1b2C3d4E5f6G7h8I9j0");
  assert.equal(textOf(["BODY", ["P", ["SPAN", ["B", "foo"]], ["I", "bar"], " ", ["SPAN"], "baz"]]), "foobar baz");
});

test("a link label is redacted on its own; a token split by a link boundary keeps its prefix outside", () => {
  assert.equal(textOf(["BODY", ["P", "Copy", ["A", "ghp_A1b2C3d4E5f6G7h8I9j0"]]]), `Copy[${SECRET_MARKER}](#e4)`);
  assert.equal(textOf(["BODY", ["P", "ghp_", ["A", "A1b2C3d4E5f6G7h8I9j0"]]]), "ghp_[A1b2C3d4E5f6G7h8I9j0](#e4)");
});

test("mainDocumentOrigin gives the origin of the snapshot's main document, null for another shape", () => {
  assert.equal(mainDocumentOrigin(page), "https://example.com");
  assert.equal(mainDocumentOrigin({ documents: "x" }), null);
  assert.equal(mainDocumentOrigin(null), null);
});

test("details, summary, fieldset, legend, figcaption, address and dialog are blocks", () => {
  for (const name of ["DETAILS", "SUMMARY", "FIELDSET", "LEGEND", "FIGCAPTION", "ADDRESS", "DIALOG"]) {
    assert.equal(textOf(["BODY", ["SPAN", "a"], [name, "b"], ["SPAN", "c"]]), "a\nb\nc", name);
  }
  assert.equal(textOf(["BODY", ["DETAILS", ["SUMMARY", "More"], "Hidden text"]]), "More\nHidden text");
});

test("only ASCII whitespace collapses; a no-break space stays as it is", () => {
  assert.equal(textOf(["BODY", ["P", "a  b  \t\r\n\fc"]]), "a  b c");
  assert.equal(textOf(["BODY", ["P", "  x  "]]), " x ");
  assert.equal(textOf(["BODY", ["PRE", "a  b\n c"]]), "a  b\nc");
  assert.equal(textOf(["BODY", ["P", ["A", "go   on"]]]), "[go   on](#e3)");
});

const FORM = domSnapshot({
  url: "https://jira.example.com/browse/X-1",
  body: [
    ["H1", {}, "Issue X-1"],
    ["A", { href: "/browse/X-2", $id: 11 }, "Next issue"],
    ["LABEL", { for: "c" }, "Comment"],
    ["TEXTAREA", { id: "c", $id: 40, $value: "SECRET-DRAFT" }],
    ["LABEL", {}, "Summary ", ["INPUT", { type: "text", $id: 41, $value: "SECRET-SUMMARY" }]],
    ["INPUT", { type: "search", placeholder: "Search issues", $id: 42 }],
    ["INPUT", { type: "password", "aria-label": "Password", $id: 43, $value: "hunter2-SECRET" }],
    ["INPUT", { type: "hidden", name: "csrf", $id: 44, $value: "SECRET-CSRF", $hidden: true }],
    ["SELECT", { "aria-label": "Status", $id: 22 }, ["OPTION", {}, "Open"], ["OPTION", { $selected: true }, "Code Review"]],
    ["BUTTON", { $id: 31 }, "Save changes"],
    ["INPUT", { type: "submit", value: "Send", $id: 32 }],
    ["DIV", { role: "button", "aria-label": "Close", $id: 33 }],
    ["DIV", { contenteditable: "true", $id: 34 }, "Draft text"],
    ["BUTTON", { $id: 35, $hidden: true }, "Hidden button"],
  ],
});

test("at the act level links, buttons and fields get element references, fields by their label and never their value", () => {
  const book = new ElementBook([], 1);
  const extract = extractPage([tab(FORM)], new Set(), () => false, book);
  assert.equal(
    extract.text,
    [
      "# Issue X-1",
      "[Next issue](#e1)Comment field [Comment](#e2) Summary field [Summary](#e3) field [Search issues](#e4) field [Password](#e5) field [Status](#e6) (options: Open | Code Review; selected: Code Review) [Save changes](#e7) [Send](#e8)",
      "[Close](#e9)",
      "[Draft text](#e10)",
    ].join("\n"),
  );
  assert.doesNotMatch(extract.text, /SECRET|hunter2|csrf|Hidden button/);
  assert.deepEqual(
    book.entries.map((e) => [e.ref, e.node, e.link]),
    [
      [1, 11, true],
      [2, 40, false],
      [3, 41, false],
      [4, 42, false],
      [5, 43, false],
      [6, 22, false],
      [7, 31, false],
      [8, 32, false],
      [9, 33, false],
      [10, 34, false],
    ],
  );
  assert.equal(book.next, 11);
  assert.deepEqual(extract.links, []);
  assert.deepEqual(extract.passwords, [":43"]);
});

test("at the act level controls carry their state, a select its selected options, and a text field never its value", () => {
  const page = domSnapshot({
    url: "https://gitlab.example.com/group/project/-/settings/merge_requests",
    body: [
      ["LABEL", {}, ["INPUT", { type: "checkbox", $id: 50, $checked: true }], "Delete source branch by default"],
      ["LABEL", {}, ["INPUT", { type: "checkbox", $id: 51 }], "Squash commits"],
      ["LABEL", {}, ["INPUT", { type: "radio", name: "m", $id: 52, $checked: true }], "Merge commit"],
      ["BUTTON", { role: "switch", "aria-checked": "false", $id: 53 }, "Auto-merge"],
      ["DIV", { role: "checkbox", "aria-checked": "mixed", "aria-label": "Select all", $id: 54 }],
      ["BUTTON", { "aria-expanded": "true", $id: 55 }, "Advanced"],
      ["A", { href: "/menu", "aria-expanded": "false", $id: 56 }, "More"],
      ["DETAILS", {}, ["SUMMARY", { $id: 57 }, "Rules"], "Body"],
      ["DETAILS", { open: "" }, ["SUMMARY", { $id: 58 }, "Open rules"], "Body"],
      ["SELECT", { "aria-label": "Labels", multiple: "", $id: 59 }, ["OPTION", { $selected: true }, "bug"], ["OPTION", {}, "docs"], ["OPTION", { $selected: true }, "ui"]],
      ["INPUT", { type: "text", "aria-label": "Merge request title template", "aria-expanded": "false", $id: 60, $value: "SECRET-TEMPLATE" }],
      ["INPUT", { type: "text", "aria-label": "Token glpat-" + "abcdefghijklmnopqrstuvwxyz", $id: 61, $value: "glpat-" + "SECRETSECRETSECRETSECRET" }],
    ],
  });
  const text = extractPage([tab(page)], new Set(), () => false, new ElementBook([], 1)).text;
  for (const part of [
    "field [Delete source branch by default](#e1) (checked)",
    "field [Squash commits](#e2) (unchecked)",
    "field [Merge commit](#e3) (checked)",
    "[Auto-merge](#e4) (unchecked)",
    "[Select all](#e5) (mixed)",
    "[Advanced](#e6) (expanded)",
    "[More](#e7) (collapsed)",
    "[Rules](#e8) (collapsed)",
    "[Open rules](#e9) (expanded)",
    "field [Labels](#e10) (options: bug | docs | ui; selected: bug | ui)",
    "field [Merge request title template](#e11) (collapsed)",
    "field [Token [ukryto sekret]](#e12)",
  ]) {
    assert.ok(text.includes(part), `${part}\n${text}`);
  }
  assert.doesNotMatch(text, /SECRET|glpat/);
  const browse = extractPage([tab(page)], new Set(), () => false).text;
  assert.doesNotMatch(browse, /\((checked|unchecked|mixed|expanded|collapsed)\)|selected:/);
});

test("a later read keeps the reference of a node it saw before and numbers new nodes after the last one", () => {
  const first = new ElementBook([], 1);
  extractPage([tab(FORM)], new Set(), () => false, first);
  const changed = domSnapshot({
    url: "https://jira.example.com/browse/X-1",
    body: [["BUTTON", { $id: 77 }, "New button"], ["BUTTON", { $id: 31 }, "Save changes"]],
  });
  const second = new ElementBook(first.entries, first.next);
  const text = extractPage([tab(changed)], new Set(), () => false, second).text;
  assert.equal(text, "[New button](#e11)[Save changes](#e7)");
  assert.deepEqual(second.entries.map((e) => e.ref), [11, 7]);
});

test("at the act level elements of a child frame session get plain references bound to the frame, and its origin is reported", () => {
  const child = domSnapshot({
    url: "https://euc-excel.officeapps.live.com/x",
    frameId: "F2",
    body: [["INPUT", { type: "text", "aria-label": "Name Box", $id: 3 }]],
  });
  const book = new ElementBook([], 1);
  const extract = extractPage(
    [tab(FORM), { snapshot: child, url: "https://euc-excel.officeapps.live.com/x", frame: "T-EXCEL" }],
    new Set(),
    (origin) => origin === "https://euc-excel.officeapps.live.com",
    book,
  );
  assert.match(extract.text, /\[Frame 1: https:\/\/euc-excel\.officeapps\.live\.com\]\nfield \[Name Box\]\(#e11\)$/);
  assert.deepEqual(book.entries.at(-1), { ref: 11, frame: "T-EXCEL", node: 3, link: false });
  assert.deepEqual(extract.frameOrigins, ["https://euc-excel.officeapps.live.com"]);
});

test("a read takes frames of at most 64 other origins and lists a frame of a further origin as not allowed", () => {
  const frames = Array.from({ length: 65 }, (_, i) => ({
    snapshot: domSnapshot({ url: `https://f${i}.example/`, frameId: `F${i}`, body: [["P", {}, `frame ${i}`]] }),
    url: `https://f${i}.example/`,
    frame: `T${i}`,
  }));
  const extract = extractPage([tab(FORM), ...frames], new Set(), () => true, new ElementBook([], 1));
  assert.equal(extract.frameOrigins.length, 64);
  assert.doesNotMatch(extract.text, /frame 64/);
  assert.deepEqual(extract.skippedFrames, [{ origin: "https://f64.example", reason: "origin_not_allowed" }]);
});

const UNNAMED_LINKS = domSnapshot({
  url: "https://example.com/",
  body: [
    ["P", {}, "Start"],
    ["A", { href: "/hidden", "aria-label": "Hidden help", $id: 1, $hidden: true }],
    ["A", { href: "/inner", $id: 2 }, ["SPAN", { $hidden: true }, "Only hidden text"]],
    ["A", { href: "/home", $id: 3 }, ["IMG", { alt: "Home", $id: 4 }]],
    ["A", { href: "/gone", $id: 5 }, ["IMG", { alt: "Hidden image", $id: 6, $hidden: true }], ["IMG", { alt: "Shown image", $id: 7 }]],
    ["SPAN", { id: "lbl" }, "Reports"],
    ["A", { href: "/reports", "aria-labelledby": "lbl", $id: 8 }],
    ["A", { href: "/settings", $id: 9 }, ["svg", {}, ["title", { $hidden: true }, "Settings"]]],
    ["A", { href: "/blank", $id: 10 }],
    ["A", { href: "/icon", $id: 13 }, ["svg", { $hidden: true }, ["title", {}, "Hidden icon"]]],
    ["A", { href: "/help", title: "Help", $id: 11 }],
    ["DIV", { role: "button", tabindex: "0", $id: 12 }],
    ["A", { href: "#", role: "button", $id: 14 }],
    ["P", {}, "End"],
  ],
});

test("at the act level a link takes its name from aria-labelledby, a rendered image or an svg title, and a hidden or unnamed link gets no reference", () => {
  const book = new ElementBook([], 1);
  const extract = extractPage([tab(UNNAMED_LINKS)], new Set(), () => false, book);
  assert.equal(extract.text, ["Start", "[Home](#e1)[Shown image](#e2)Reports[Reports](#e3)[Settings](#e4)[Help](#e5)", "[button](#e6)", "[button](#e7)", "End"].join("\n"));
  assert.doesNotMatch(extract.text, /\[a\]|Hidden help|Only hidden text|Hidden image|Hidden icon/);
  assert.deepEqual(
    book.entries.map((e) => e.node),
    [3, 5, 8, 9, 11, 12, 14],
  );
});

test("at the browse level unnamed links stay out of the text as before", () => {
  const extract = extractPage([tab(UNNAMED_LINKS)], new Set());
  assert.doesNotMatch(extract.text, /\[a\]|Hidden help|Only hidden text|Home|Shown image|Settings/);
});

const CONTENTS_LINKS = domSnapshot({
  url: "https://example.com/",
  body: [
    ["A", { href: "/card", $id: 1, $contents: true }, ["DIV", {}, "Card title"]],
    ["A", { href: "/none", $id: 2, $hidden: true }, "Hidden card"],
    ["A", { href: "/icons", $id: 3 }, ["IMG", { alt: "", $id: 4 }], ["IMG", { alt: "Profile", $id: 5 }]],
    ["svg", {}, ["title", { $hidden: true }, "Outer drawing"], ["A", { href: "/inner", $id: 6 }, ["circle", {}]]],
    ["svg", {}, ["A", { href: "/bar", $id: 7 }, ["title", { $hidden: true }, "Sales bar"], ["rect", {}]]],
    ["A", { href: "/empty", "aria-label": "Empty card", $id: 8, $contents: true }, ["SPAN", { $hidden: true }, "Hidden"]],
  ],
});

test("a link with display: contents keeps its reference and name at the browse and the act level, a link with display: none stays out", () => {
  const browse = extractPage([tab(CONTENTS_LINKS)], new Set());
  assert.match(browse.text, /\[Card title\]\(#/);
  assert.doesNotMatch(browse.text, /Hidden card/);
  const book = new ElementBook([], 1);
  const act = extractPage([tab(CONTENTS_LINKS)], new Set(), () => false, book);
  assert.match(act.text, /\[Card title\]\(#e1\)/);
  assert.doesNotMatch(act.text, /Hidden card/);
  assert.ok(!book.entries.some((e) => e.node === 2));
});

test("a link takes the first rendered image with a non-empty alt, its own svg title, and no title of an svg around it", () => {
  const book = new ElementBook([], 1);
  const extract = extractPage([tab(CONTENTS_LINKS)], new Set(), () => false, book);
  assert.match(extract.text, /\[Profile\]\(#e\d+\)/);
  assert.match(extract.text, /\[Sales bar\]\(#e\d+\)/);
  assert.doesNotMatch(extract.text, /Outer drawing/);
  assert.ok(!book.entries.some((e) => e.node === 6));
});

test("a link with no box of its own and no rendered descendant gets no reference even with a name", () => {
  const book = new ElementBook([], 1);
  const extract = extractPage([tab(CONTENTS_LINKS)], new Set(), () => false, book);
  assert.doesNotMatch(extract.text, /Empty card/);
  assert.ok(!book.entries.some((e) => e.node === 8));
});
