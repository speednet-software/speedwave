import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { SECRET_MARKER } from "../src/sw/secrets.ts";
import { extractPage, mainDocumentOrigin, type FrameCapture } from "../src/sw/text.ts";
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
  });
});

test("no input value, script, style, hidden node, attribute, href, foreign-extension node or skipped frame reaches the text", () => {
  const captures: FrameCapture[] = [tab(page), { snapshot: child, url: null }, { snapshot: foreign, url: null }];
  const text = extractPage(captures, ADS).text;
  assert.doesNotMatch(text, /SECRET|HREF|token|\/home|\/doc/);
  const old = extractPage([tab(sample)], new Set()).text;
  assert.doesNotMatch(old, /SECRET|color: red|\?q=1/);
});

test("the RM-87100 sample keeps its text, now with the heading marked and the frame labelled", () => {
  assert.deepEqual(extractPage([tab(sample)], new Set()), {
    origin: "https://example.com",
    text: "# Visible heading\nParagraph with spaces\n[Frame 1: https://example.com]\nSame-origin frame text",
    skippedFrames: [{ origin: "https://ads.other.example", reason: "origin_not_allowed" }],
    links: [],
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
  assert.deepEqual(extractPage([tab({ strings: [], documents: [] })], new Set()), { origin: null, text: "", skippedFrames: [], links: [] });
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
