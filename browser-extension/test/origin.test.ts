import assert from "node:assert/strict";
import { test } from "node:test";
import { webOrigin } from "../src/sw/origin.ts";

const NodeUrl = globalThis.URL;

class ChromeLikeUrl extends NodeUrl {
  get origin(): string {
    return `${this.protocol}//${this.host}`;
  }
}

const NOT_WEB = [
  "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda/panel.html",
  "file:///etc/hosts",
  "file://server/share/doc.html",
  "chrome://settings/",
  "ftp://example.com/",
  "not a url",
];

function check(): void {
  assert.equal(webOrigin("https://example.com/a?b=1#c"), "https://example.com");
  assert.equal(webOrigin("http://localhost:8080/x"), "http://localhost:8080");
  for (const url of NOT_WEB) {
    assert.equal(webOrigin(url), null, url);
  }
}

test("webOrigin accepts only http and https URLs", () => {
  check();
});

test("webOrigin accepts only http and https URLs when the URL origin names any scheme, as in Chrome", () => {
  globalThis.URL = ChromeLikeUrl;
  try {
    check();
  } finally {
    globalThis.URL = NodeUrl;
  }
});
