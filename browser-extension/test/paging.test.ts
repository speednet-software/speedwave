import assert from "node:assert/strict";
import { test } from "node:test";
import { pageOf } from "../src/sw/paging.ts";
import { MAX_PAGE_TEXT_CHARS } from "../src/sw/protocol.ts";
import { SECRET_MARKER } from "../src/sw/secrets.ts";

test("a short text is one page with no cursor", () => {
  assert.deepEqual(pageOf("hello", null), { text: "hello", cursor: null });
  assert.deepEqual(pageOf("", null), { text: "", cursor: null });
});

test("pages are cut in code points and the cursor is the code-point offset of the next page", () => {
  const emoji = "\u{1f600}";
  const text = emoji.repeat(MAX_PAGE_TEXT_CHARS + 10);
  const first = pageOf(text, null);
  assert.equal([...first.text].length, MAX_PAGE_TEXT_CHARS);
  assert.equal(first.cursor, MAX_PAGE_TEXT_CHARS);
  const second = pageOf(text, first.cursor);
  assert.equal(second.text, emoji.repeat(10));
  assert.equal(second.cursor, null);
  assert.deepEqual(pageOf("a".repeat(MAX_PAGE_TEXT_CHARS), 0), { text: "a".repeat(MAX_PAGE_TEXT_CHARS), cursor: null });
});

test("a cursor at or past the end gives an empty last page", () => {
  assert.deepEqual(pageOf("abc", 3), { text: "", cursor: null });
  assert.deepEqual(pageOf("abc", 4_000_000_000), { text: "", cursor: null });
});

test("a page does not end inside the secret marker", () => {
  for (const offset of [1, 7, SECRET_MARKER.length - 1]) {
    const text = "a".repeat(MAX_PAGE_TEXT_CHARS - offset) + SECRET_MARKER + "tail";
    const first = pageOf(text, null);
    assert.equal(first.text, "a".repeat(MAX_PAGE_TEXT_CHARS - offset));
    assert.equal(first.cursor, MAX_PAGE_TEXT_CHARS - offset);
    assert.deepEqual(pageOf(text, first.cursor), { text: SECRET_MARKER + "tail", cursor: null });
  }
  const emoji = "\u{1f600}".repeat(MAX_PAGE_TEXT_CHARS - 3) + SECRET_MARKER;
  assert.equal(pageOf(emoji, null).cursor, MAX_PAGE_TEXT_CHARS - 3);
  const exact = "a".repeat(MAX_PAGE_TEXT_CHARS - SECRET_MARKER.length) + SECRET_MARKER + "tail";
  assert.equal(pageOf(exact, null).cursor, MAX_PAGE_TEXT_CHARS);
});
