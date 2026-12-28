import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { isFromPanel, isPanelRequest } from "../src/sw/controller.ts";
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

test("only the panel's commands are accepted as requests", () => {
  for (const cmd of ["connect", "pair", "stop", "resume", "end"]) {
    assert.equal(isPanelRequest({ cmd }), true, cmd);
  }
  assert.equal(isPanelRequest({ cmd: "add_tab", tabId: 7 }), true);
  assert.equal(isPanelRequest({ cmd: "remove_tab", tabId: 7 }), true);
  assert.equal(isPanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" }), true);
  assert.equal(isPanelRequest({ cmd: "consent", origin: "https://example.com", address: null, allow: true }), true);
  assert.equal(isPanelRequest({ cmd: "consent", origin: "http://localhost:3000", address: null, allow: false }), true);
  assert.equal(isPanelRequest({ cmd: "consent", origin: "https://example.com", address: "https://example.com/a?b=c", allow: true }), true);
  for (const answer of ["deny", "once", "task"]) {
    assert.equal(isPanelRequest({ cmd: "answer", consentId: "k1", digest: "d", answer }), true, answer);
  }
  assert.equal(isPanelRequest({ cmd: "screenshots", origin: "https://euc-excel.officeapps.live.com", setUp: true }), true);
  assert.equal(isPanelRequest({ cmd: "screenshots", origin: "https://example.com", setUp: false }), true);
  for (const request of [
    { cmd: "add_tab" },
    { cmd: "remove_tab" },
    { cmd: "remove_tab", tabId: "7" },
    { cmd: "remove_tab", tabId: 1.5 },
    { cmd: "add_tab", tabId: "7" },
    { cmd: "add_tab", tabId: 7, projectLabel: null },
    { cmd: "detach" },
    null,
    "stop",
    { cmd: "consent", origin: "https://example.com", address: null },
    { cmd: "consent", origin: "https://example.com", allow: true },
    { cmd: "consent", origin: "https://example.com/path", address: null, allow: true },
    { cmd: "consent", origin: "https://example.com", address: null, allow: "yes" },
    { cmd: "consent", origin: "https://example.com", address: 1, allow: true },
    { cmd: "consent", origin: 1, address: null, allow: true },
    { cmd: "answer", consentId: "k1", digest: "d", answer: "always" },
    { cmd: "answer", consentId: "k1", answer: "once" },
    { cmd: "answer", consentId: 1, digest: "d", answer: "once" },
    { cmd: "answer", consentId: "k1", digest: null, answer: "deny" },
    { cmd: "screenshots", origin: "https://example.com/sheet", setUp: true },
    { cmd: "screenshots", origin: "https://example.com", setUp: "yes" },
    { cmd: "screenshots", origin: "https://example.com" },
    { cmd: "screenshots", setUp: true },
  ]) {
    assert.equal(isPanelRequest(request), false, JSON.stringify(request));
  }
});
