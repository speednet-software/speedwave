import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { extractPage, type FrameCapture } from "../src/sw/text.ts";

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
  "Srcdoc text [srcdoc link](#e201)",
].join("\n");

const PAGE_SKIPPED = [
  { origin: "https://sub.example.com", reason: "origin_not_allowed" },
  { origin: "https://sub.example.com", reason: "origin_not_allowed" },
  { origin: "https://example.com", reason: "ad" },
  { origin: null, reason: "origin_not_allowed" },
];

test("the main document gives headings, list items and links with element references, same-origin frames follow", () => {
  assert.deepEqual(extractPage([tab(page)], ADS), {
    origin: "https://example.com",
    text: PAGE_TEXT,
    skippedFrames: PAGE_SKIPPED,
  });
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

test("a main snapshot of an unexpected shape throws; a child one counts as unavailable", () => {
  assert.throws(() => extractPage([tab({ documents: "x" })], new Set()));
  assert.deepEqual(extractPage([tab({ strings: [], documents: [] })], new Set()), { origin: null, text: "", skippedFrames: [] });
  const withBadChild = extractPage([tab(textSnapshot("x")), { snapshot: { documents: 1 }, url: "https://a.example/" }], new Set());
  assert.deepEqual(withBadChild.skippedFrames, [{ origin: "https://a.example", reason: "unavailable" }]);
});

test("a main document without a web origin gives a null origin", () => {
  const snapshot = textSnapshot("x") as { strings: string[] };
  snapshot.strings[0] = "chrome://settings/";
  assert.equal(extractPage([tab(snapshot)], new Set()).origin, null);
});
