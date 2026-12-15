import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { BROWSE_CDP_METHODS, onCdpEvent, sendCommand, type CdpEvent } from "../src/sw/debugger.ts";
import { installFakeChrome, type FakeChrome } from "./support/fake-chrome.ts";

let fake: FakeChrome;
let seen: [number, CdpEvent][];

beforeEach(() => {
  fake = installFakeChrome();
  fake.addTab({ id: 7 });
  fake.attached.add(7);
  seen = [];
  onCdpEvent((tabId, event) => seen.push([tabId, event]));
});

function storeSession(level: "view" | "browse"): void {
  fake.session.data.set("session", { id: "s1", level, sites: { mode: "list", rules: [] }, tabs: [] });
}

test("a browse method is sent only for a session at the browse level, the releasing Fetch methods always", async () => {
  const starting = BROWSE_CDP_METHODS.filter((m) => !["Fetch.disable", "Fetch.continueRequest", "Fetch.failRequest"].includes(m));
  for (const level of [null, "view"] as const) {
    if (level === null) {
      fake.session.data.delete("session");
    } else {
      storeSession(level);
    }
    for (const method of starting) {
      await assert.rejects(sendCommand({ tabId: 7 }, method, {}), /browse level/, `${method} at ${level}`);
    }
    for (const method of ["Fetch.disable", "Fetch.continueRequest", "Fetch.failRequest"] as const) {
      assert.deepEqual(await sendCommand({ tabId: 7 }, method, {}), {}, method);
    }
  }
  assert.ok(!fake.cdpCalls.some((c) => starting.includes(c.method as (typeof starting)[number])));
  storeSession("browse");
  for (const method of BROWSE_CDP_METHODS) {
    if (method !== "Page.navigate") {
      const params = method === "Input.dispatchMouseEvent" ? { type: "mouseWheel" } : {};
      assert.deepEqual(await sendCommand({ tabId: 7 }, method, params), {}, method);
    }
  }
});

test("Input.dispatchMouseEvent reaches CDP only as a mouseWheel event", async () => {
  storeSession("browse");
  for (const params of [{ type: "mousePressed", x: 1, y: 1, button: "left", clickCount: 1 }, { type: "mouseMoved", x: 1, y: 1 }, {}]) {
    await assert.rejects(sendCommand({ tabId: 7 }, "Input.dispatchMouseEvent", params), /mouseWheel/, JSON.stringify(params));
  }
  assert.deepEqual(fake.cdpCalls, []);
  const wheel = { type: "mouseWheel", x: 1, y: 1, deltaX: 0, deltaY: 100 };
  assert.deepEqual(await sendCommand({ tabId: 7 }, "Input.dispatchMouseEvent", wheel), {});
  assert.deepEqual(fake.cdpCalls.map((c) => c.method), ["Input.dispatchMouseEvent"]);
});

test("Fetch and Page events of the tab's own session become page events without their other params", () => {
  fake.onEvent.fire({ tabId: 7 }, "Fetch.requestPaused", {
    requestId: "R1",
    request: { url: "https://example.com/a", headers: { Cookie: "x" } },
    frameId: "F",
    resourceType: "Document",
  });
  fake.onEvent.fire({ tabId: 7 }, "Fetch.requestPaused", {
    requestId: "R2",
    request: { url: "https://example.com/f.zip" },
    frameId: "C",
    responseStatusCode: 200,
    responseHeaders: [
      { name: "Content-Type", value: "application/zip" },
      { name: "Content-Disposition", value: 'attachment; filename="f.zip"' },
    ],
  });
  fake.onEvent.fire({ tabId: 7 }, "Fetch.requestPaused", {
    requestId: "R3",
    request: { url: "https://example.com/b" },
    responseStatusCode: 302,
    responseHeaders: [{ name: "content-disposition", value: "inline" }],
  });
  fake.onEvent.fire({ tabId: 7 }, "Page.frameNavigated", { frame: { id: "F", url: "https://example.com/" } });
  fake.onEvent.fire({ tabId: 7 }, "Page.frameNavigated", { frame: { id: "C", parentId: "F", url: "https://x.example/" } });
  fake.onEvent.fire({ tabId: 7 }, "Page.downloadWillBegin", { url: "blob:https://example.com/1", guid: "g", frameId: "F" });
  fake.onEvent.fire({ tabId: 7, sessionId: "S1" }, "Page.frameNavigated", { frame: { id: "X" } });
  fake.onEvent.fire({ tabId: 7, sessionId: "S1" }, "Fetch.requestPaused", { requestId: "R4", request: { url: "https://x/" } });
  fake.onEvent.fire({ tabId: 7 }, "Fetch.requestPaused", { requestId: 5, request: { url: "https://x/" } });
  fake.onEvent.fire({ tabId: 7 }, "Page.downloadWillBegin", {});
  assert.deepEqual(seen, [
    [7, { kind: "paused", requestId: "R1", frameId: "F", url: "https://example.com/a", stage: "request", attachment: false }],
    [7, { kind: "paused", requestId: "R2", frameId: "C", url: "https://example.com/f.zip", stage: "response", attachment: true }],
    [7, { kind: "paused", requestId: "R3", frameId: null, url: "https://example.com/b", stage: "response", attachment: false }],
    [7, { kind: "main_frame_navigated" }],
    [7, { kind: "download", url: "blob:https://example.com/1" }],
  ]);
});
