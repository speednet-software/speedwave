import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { isFromPanel } from "../src/sw/controller.ts";
import { installFakeChrome } from "./support/fake-chrome.ts";

const OWN_ID = "idfhaokoogcmdgjaippibfcflfaoafda";
const OTHER_ID = "abcdefghijklmnopabcdefghijklmnop";

beforeEach(() => {
  installFakeChrome(OWN_ID);
});

test("a message from the extension's own panel page is accepted", () => {
  assert.equal(isFromPanel({ id: OWN_ID, url: `chrome-extension://${OWN_ID}/panel.html` }), true);
  assert.equal(isFromPanel({ id: OWN_ID, url: `chrome-extension://${OWN_ID}/panel.html?x=1#top` }), true);
});

test("a message from another extension, another page or without a URL is rejected", () => {
  const rejected: { id?: string; url?: string }[] = [
    { id: OTHER_ID, url: `chrome-extension://${OWN_ID}/panel.html` },
    { id: OTHER_ID, url: `chrome-extension://${OTHER_ID}/panel.html` },
    { url: `chrome-extension://${OWN_ID}/panel.html` },
    { id: OWN_ID },
    { id: OWN_ID, url: `chrome-extension://${OWN_ID}/other.html` },
    { id: OWN_ID, url: `chrome-extension://${OWN_ID}/panel.html/x` },
    { id: OWN_ID, url: `chrome-extension://${OTHER_ID}/panel.html` },
    { id: OWN_ID, url: "https://example.com/panel.html" },
    { id: OWN_ID, url: "not a url" },
  ];
  for (const sender of rejected) {
    assert.equal(isFromPanel(sender), false, JSON.stringify(sender));
  }
});
