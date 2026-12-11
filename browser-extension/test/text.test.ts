import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { extractVisibleText, MAX_TEXT_LENGTH } from "../src/sw/text.ts";

const sample: unknown = JSON.parse(readFileSync(new URL("./data/domsnapshot-sample.json", import.meta.url), "utf8"));

test("extracts rendered text nodes of the main document and same-origin frames", () => {
  const page = extractVisibleText(sample);
  assert.equal(page.origin, "https://example.com");
  assert.equal(page.text, "Visible heading Paragraph with spaces Same-origin frame text");
});

test("never returns input values, scripts, hidden nodes, attributes, sources or cross-origin frames", () => {
  const page = extractVisibleText(sample);
  assert.doesNotMatch(page.text, /SECRET/);
  assert.doesNotMatch(page.text, /color: red/);
  assert.doesNotMatch(page.text, /\?q=1/);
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

test("cuts the text at 48 000 characters without splitting a surrogate pair", () => {
  assert.equal(extractVisibleText(textSnapshot("a".repeat(60_000))).text.length, MAX_TEXT_LENGTH);
  const emoji = "a".repeat(MAX_TEXT_LENGTH - 1) + "\u{1F600}" + "b";
  const cut = extractVisibleText(textSnapshot(emoji)).text;
  assert.equal(cut.length, MAX_TEXT_LENGTH - 1);
  assert.doesNotMatch(cut, /[\ud800-\udbff]$/);
});

test("replaces a lone surrogate in the page text with U+FFFD", () => {
  assert.equal(extractVisibleText(textSnapshot("a\ud800b \udc00c \u{1F600}")).text, "a\ufffdb \ufffdc \u{1F600}");
});

test("rejects a snapshot of an unexpected shape", () => {
  assert.throws(() => extractVisibleText({ documents: "x" }));
  assert.deepEqual(extractVisibleText({ strings: [], documents: [] }), { origin: null, text: "" });
});
