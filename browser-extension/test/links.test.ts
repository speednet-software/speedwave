import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { linkUrl } from "../src/sw/links.ts";
import { asSnapshot, type Snapshot } from "../src/sw/snapshot.ts";

const page = asSnapshot(JSON.parse(readFileSync(new URL("./data/snapshot-page.json", import.meta.url), "utf8")));

function withBase(snapshot: Snapshot, document: number, base: string): Snapshot {
  const copy = structuredClone(snapshot);
  copy.strings.push(base);
  (copy.documents[document] as Record<string, unknown>)["baseURL"] = copy.strings.length - 1;
  return copy;
}

test("a link reference resolves to the href of its A element against the document's base URL", () => {
  assert.equal(linkUrl(page, 101), "https://example.com/home?token=HREF-SECRET-1");
  assert.equal(linkUrl(page, 102), "https://example.com/empty");
  assert.equal(linkUrl(page, 103), "https://example.com/doc?key=HREF-SECRET-2");
  assert.equal(linkUrl(withBase(page, 0, "https://cdn.example.net/base/"), 101), "https://cdn.example.net/home?token=HREF-SECRET-1");
});

test("a link inside a frame of the snapshot resolves to nothing, only the main document's links can be followed", () => {
  assert.equal(linkUrl(page, 201), null);
  assert.equal(linkUrl(withBase(page, 1, "https://example.com/app"), 201), null);
});

test("a node that is no A element with an href, or is missing, resolves to nothing", () => {
  assert.equal(linkUrl(page, 1019), null);
  assert.equal(linkUrl(page, 1000), null);
  assert.equal(linkUrl(page, 1005), null);
  assert.equal(linkUrl(page, 999_999), null);
  const relativeOnly = structuredClone(page);
  relativeOnly.strings[0] = "about:blank";
  assert.equal(linkUrl(relativeOnly, 101), null);
});
