import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import {
  BROWSE_CDP_METHODS,
  CDP_METHODS,
  ISOLATED_WORLD,
  onCdpEvent,
  SELECT_CONTENTS,
  SELECT_OPTIONS,
  sendCommand,
  TEXT_FINGERPRINT,
  textFingerprintOf,
  VIEW_CDP_METHODS,
  type CdpEvent,
  type CdpMethod,
} from "../src/sw/debugger.ts";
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

function storeSession(level: "view" | "browse" | "act"): void {
  fake.session.data.set("session", { id: "s1", level, sites: { mode: "list", rules: [] }, tabs: [] });
}

test("a browse method is sent only for a session at the browse or act level, the releasing Fetch methods always", async () => {
  const starting = BROWSE_CDP_METHODS.filter((m) => !["Fetch.disable", "Fetch.continueRequest", "Fetch.failRequest"].includes(m));
  for (const level of [null, "view"] as const) {
    if (level === null) {
      fake.session.data.delete("session");
    } else {
      storeSession(level);
    }
    for (const method of starting) {
      const params = method === "Input.dispatchMouseEvent" ? { type: "mouseWheel" } : {};
      await assert.rejects(sendCommand({ tabId: 7 }, method, params), /browse level/, `${method} at ${level}`);
    }
    for (const method of ["Fetch.disable", "Fetch.continueRequest", "Fetch.failRequest"] as const) {
      assert.deepEqual(await sendCommand({ tabId: 7 }, method, {}), {}, method);
    }
  }
  assert.ok(!fake.cdpCalls.some((c) => starting.includes(c.method as (typeof starting)[number])));
  for (const level of ["browse", "act"] as const) {
    storeSession(level);
    for (const method of BROWSE_CDP_METHODS) {
      if (method !== "Page.navigate") {
        const params = method === "Input.dispatchMouseEvent" ? { type: "mouseWheel" } : {};
        assert.deepEqual(await sendCommand({ tabId: 7 }, method, params), {}, `${method} at ${level}`);
      }
    }
  }
});

test("below the act level Input.dispatchMouseEvent reaches CDP only as a mouseWheel event", async () => {
  storeSession("browse");
  for (const params of [{ type: "mousePressed", x: 1, y: 1, button: "left", clickCount: 1 }, { type: "mouseMoved", x: 1, y: 1 }, {}]) {
    await assert.rejects(sendCommand({ tabId: 7 }, "Input.dispatchMouseEvent", params), /act level/, JSON.stringify(params));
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
  fake.onEvent.fire({ tabId: 7 }, "Page.loadEventFired", { timestamp: 1 });
  fake.onEvent.fire({ tabId: 7 }, "Page.downloadWillBegin", { url: "blob:https://example.com/1", guid: "g", frameId: "F" });
  fake.onEvent.fire({ tabId: 7, sessionId: "S1" }, "Page.frameNavigated", { frame: { id: "X" } });
  fake.onEvent.fire({ tabId: 7, sessionId: "S1" }, "Page.loadEventFired", { timestamp: 1 });
  fake.onEvent.fire({ tabId: 7, sessionId: "S1" }, "Fetch.requestPaused", { requestId: "R4", request: { url: "https://x/" } });
  fake.onEvent.fire({ tabId: 7 }, "Fetch.requestPaused", { requestId: 5, request: { url: "https://x/" } });
  fake.onEvent.fire({ tabId: 7 }, "Page.downloadWillBegin", {});
  assert.deepEqual(seen, [
    [7, { kind: "paused", requestId: "R1", frameId: "F", url: "https://example.com/a", stage: "request", attachment: false }],
    [7, { kind: "paused", requestId: "R2", frameId: "C", url: "https://example.com/f.zip", stage: "response", attachment: true }],
    [7, { kind: "paused", requestId: "R3", frameId: null, url: "https://example.com/b", stage: "response", attachment: false }],
    [7, { kind: "main_frame_navigated" }],
    [7, { kind: "main_frame_loaded" }],
    [7, { kind: "download", url: "blob:https://example.com/1" }],
  ]);
});

const ACT_CDP_METHODS = CDP_METHODS.filter((m) => !(VIEW_CDP_METHODS as readonly string[]).includes(m) && !(BROWSE_CDP_METHODS as readonly string[]).includes(m));
const RELEASING = ["Overlay.hideHighlight", "Overlay.disable", "DOM.disable", "Runtime.releaseObject"];

function actParams(method: string): Record<string, unknown> {
  switch (method) {
    case "Input.dispatchKeyEvent":
      return { type: "keyDown", key: "a", text: "a" };
    case "Runtime.callFunctionOn":
      return { functionDeclaration: SELECT_OPTIONS, objectId: "o1", arguments: [{ value: ["A"] }] };
    case "DOM.resolveNode":
      return { backendNodeId: 5, executionContextId: 3 };
    case "Page.createIsolatedWorld":
      return { frameId: "F", worldName: ISOLATED_WORLD };
    case "Overlay.highlightNode":
      return { backendNodeId: 5, highlightConfig: { showInfo: false } };
    default:
      return {};
  }
}

test("an act method is sent only for a session at the act level, the releasing ones always", async () => {
  for (const method of ACT_CDP_METHODS) {
    fake.cdp.set(method, () => ({}));
  }
  fake.cdp.set("Page.createIsolatedWorld", () => ({ executionContextId: 3 }));
  for (const level of [null, "view", "browse"] as const) {
    if (level === null) {
      fake.session.data.delete("session");
    } else {
      storeSession(level);
    }
    for (const method of ACT_CDP_METHODS.filter((m) => !RELEASING.includes(m))) {
      await assert.rejects(sendCommand({ tabId: 7 }, method, actParams(method)), /act level/, `${method} at ${level}`);
    }
    for (const method of RELEASING) {
      assert.deepEqual(await sendCommand({ tabId: 7 }, method as CdpMethod, {}), {}, method);
    }
    assert.deepEqual(await sendCommand({ tabId: 7 }, "Emulation.setFocusEmulationEnabled", { enabled: false }), {});
  }
  assert.ok(!fake.cdpCalls.some((c) => !RELEASING.includes(c.method) && c.method !== "Emulation.setFocusEmulationEnabled"));
  storeSession("act");
  for (const method of ACT_CDP_METHODS) {
    assert.notEqual(await sendCommand({ tabId: 7 }, method, actParams(method)), undefined, method);
  }
  for (const type of ["mouseMoved", "mousePressed", "mouseReleased", "mouseWheel"]) {
    fake.cdp.set("Input.dispatchMouseEvent", () => ({}));
    assert.deepEqual(await sendCommand({ tabId: 7 }, "Input.dispatchMouseEvent", { type, x: 1, y: 1 }), {}, type);
  }
});

test("the frame geometry methods reach CDP at the view level with a frame id or a backend node id only", async () => {
  storeSession("view");
  fake.cdp.set("DOM.getFrameOwner", () => ({}));
  fake.cdp.set("DOM.getBoxModel", () => ({}));
  assert.deepEqual(await sendCommand({ tabId: 7 }, "DOM.getFrameOwner", { frameId: "F1" }), {});
  assert.deepEqual(await sendCommand({ tabId: 7, sessionId: "S1" }, "DOM.getBoxModel", { backendNodeId: 5 }), {});
  const refused: [CdpMethod, Record<string, unknown>][] = [
    ["DOM.getFrameOwner", {}],
    ["DOM.getFrameOwner", { frameId: 5 }],
    ["DOM.getFrameOwner", { frameId: "F1", depth: -1 }],
    ["DOM.getBoxModel", { nodeId: 5 }],
    ["DOM.getBoxModel", { objectId: "o1" }],
    ["DOM.getBoxModel", { backendNodeId: "5" }],
    ["DOM.getBoxModel", { backendNodeId: 5, objectId: "o1" }],
  ];
  for (const [method, params] of refused) {
    await assert.rejects(sendCommand({ tabId: 7 }, method, params), /takes only/, `${method} ${JSON.stringify(params)}`);
  }
  assert.equal(fake.cdpCalls.length, 2);
});

test("act methods reach CDP only with the parameters the extension's tools use", async () => {
  storeSession("act");
  for (const method of ACT_CDP_METHODS) {
    fake.cdp.set(method, () => ({}));
  }
  const refused: [string, Record<string, unknown>][] = [
    ["Input.dispatchMouseEvent", { type: "mouseDragged", x: 1, y: 1 }],
    ["Input.dispatchMouseEvent", { type: "mousePressed", x: 1, y: 1, modifiers: 2 }],
    ["Input.dispatchKeyEvent", { type: "keyDown", key: "a", modifiers: 4 }],
    ["Input.dispatchKeyEvent", { type: "keyDown", key: "v", commands: ["paste"] }],
    ["Input.dispatchKeyEvent", { type: "keyDown", key: "Tab" }],
    ["Input.dispatchKeyEvent", { type: "keyDown", key: "Unidentified", windowsVirtualKeyCode: 9 }],
    ["Input.dispatchKeyEvent", { type: "rawKeyDown", nativeVirtualKeyCode: 9 }],
    ["Input.dispatchKeyEvent", { type: "keyDown", code: "Tab" }],
    ["Input.dispatchKeyEvent", { type: "press", key: "a" }],
    ["Runtime.callFunctionOn", { functionDeclaration: "function () { return document.cookie; }", objectId: "o1" }],
    ["Runtime.callFunctionOn", { functionDeclaration: SELECT_OPTIONS, executionContextId: 1 }],
    ["DOM.resolveNode", { backendNodeId: 5 }],
    ["Page.createIsolatedWorld", { frameId: "F", worldName: "other" }],
    ["Page.createIsolatedWorld", { frameId: "F", worldName: ISOLATED_WORLD, grantUniveralAccess: true }],
    ["Overlay.highlightNode", { backendNodeId: 5, highlightConfig: { showInfo: true } }],
    ["Overlay.highlightNode", { backendNodeId: 5 }],
  ];
  for (const [method, params] of refused) {
    await assert.rejects(sendCommand({ tabId: 7 }, method as CdpMethod, params), undefined, `${method} ${JSON.stringify(params)}`);
  }
  assert.deepEqual(fake.cdpCalls, []);
});

test("each of the extension's world functions reaches CDP on a resolved node, a changed copy of one does not", async () => {
  storeSession("act");
  fake.cdp.set("Runtime.callFunctionOn", () => ({}));
  for (const functionDeclaration of [SELECT_OPTIONS, TEXT_FINGERPRINT, SELECT_CONTENTS]) {
    await sendCommand({ tabId: 7 }, "Runtime.callFunctionOn", { functionDeclaration, objectId: "o1", arguments: [] });
  }
  await assert.rejects(
    sendCommand({ tabId: 7 }, "Runtime.callFunctionOn", { functionDeclaration: SELECT_CONTENTS.replace("return;", "return 1;"), objectId: "o1" }),
  );
  assert.equal(fake.cdpCalls.length, 3);
});

test("TEXT_FINGERPRINT in the page and textFingerprintOf in the service worker give the same FNV-1a fingerprint of a text", () => {
  const page = new Function(`return ${TEXT_FINGERPRINT}`)() as (this: { textContent: string | null }) => unknown;
  const known: [string, string][] = [
    ["", "0:2166136261"],
    ["a", "1:3826002220"],
    ["foobar", "6:3214735720"],
  ];
  for (const [text, fingerprint] of known) {
    assert.equal(page.call({ textContent: text }), fingerprint, text);
    assert.equal(textFingerprintOf(text), fingerprint, text);
  }
  assert.equal(page.call({ textContent: null }), "0:2166136261");
  for (const text of ["zażółć gęślą jaźń", "\u{1F600} \u{20BB7}", "a\u0000b\nc", "x".repeat(100_000)]) {
    assert.equal(page.call({ textContent: text }), textFingerprintOf(text), text.slice(0, 20));
  }
  assert.equal(textFingerprintOf("\u{1F600}").split(":")[0], "2");
});

test("SELECT_CONTENTS selects a native field's whole value or the contents of the editing host it runs on, throws on any other node, focuses nothing and returns nothing", () => {
  class FakeInput {
    selected = false;
    select(): void {
      this.selected = true;
    }
  }
  class FakeTextArea extends FakeInput {}
  const globals = globalThis as Record<string, unknown>;
  globals["HTMLInputElement"] = FakeInput;
  globals["HTMLTextAreaElement"] = FakeTextArea;
  try {
    const run = new Function(`return ${SELECT_CONTENTS}`)() as (this: unknown) => unknown;
    for (const field of [new FakeInput(), new FakeTextArea()]) {
      assert.equal(run.call(field), undefined);
      assert.equal(field.selected, true);
    }
    const ranges: unknown[] = [];
    let cleared = 0;
    const doc = {
      createRange: () => ({ selectNodeContents: (node: unknown) => ranges.push(node) }),
      getSelection: () => ({ removeAllRanges: () => cleared++, addRange: () => undefined }),
    };
    let focused = 0;
    const editable = (parent: unknown, isContentEditable: boolean) => ({
      parentElement: parent,
      isContentEditable,
      ownerDocument: doc,
      focus(): void {
        focused++;
      },
    });
    const page = editable(null, false);
    const host = editable(page, true);
    assert.equal(run.call(host), undefined);
    assert.deepEqual(ranges, [host]);
    assert.equal(cleared, 1);
    assert.equal(run.call(editable(null, true)), undefined);
    assert.equal(ranges.length, 2);
    assert.throws(() => run.call(editable(host, true)));
    assert.throws(() => run.call(editable(page, false)));
    assert.equal(ranges.length, 2);
    assert.equal(cleared, 2);
    assert.equal(focused, 0);
  } finally {
    delete globals["HTMLInputElement"];
    delete globals["HTMLTextAreaElement"];
  }
});

test("a page dialog becomes an event from any session of the tab, with its kind and message only", () => {
  fake.onEvent.fire({ tabId: 7 }, "Page.javascriptDialogOpening", {
    url: "https://example.com/secret?token=1",
    frameId: "F",
    message: "Delete the row?",
    type: "confirm",
    hasBrowserHandler: true,
    defaultPrompt: "",
  });
  fake.onEvent.fire({ tabId: 7, sessionId: "S1" }, "Page.javascriptDialogOpening", { message: "Leave?", type: "beforeunload" });
  fake.onEvent.fire({ tabId: 7 }, "Page.javascriptDialogOpening", { message: "x", type: "unknown" });
  fake.onEvent.fire({ tabId: 7 }, "Page.javascriptDialogClosed", { result: true, userInput: "typed" });
  fake.onEvent.fire({ tabId: 7 }, "DOM.childNodeInserted", { node: { nodeValue: "hunter2" } });
  assert.deepEqual(seen, [
    [7, { kind: "dialog_opened", sessionId: null, type: "confirm", message: "Delete the row?" }],
    [7, { kind: "dialog_opened", sessionId: "S1", type: "beforeunload", message: "Leave?" }],
    [7, { kind: "dialog_closed" }],
  ]);
});

test("DOM.resolveNode goes only into an isolated world this extension created in the same session", async () => {
  storeSession("act");
  fake.cdp.set("Page.createIsolatedWorld", () => ({ executionContextId: 41 }));
  fake.cdp.set("DOM.resolveNode", () => ({ object: { objectId: "o" } }));
  await assert.rejects(sendCommand({ tabId: 7 }, "DOM.resolveNode", { backendNodeId: 5, executionContextId: 41 }), /isolated world/);
  await sendCommand({ tabId: 7, sessionId: "S1" }, "Page.createIsolatedWorld", { frameId: "F", worldName: ISOLATED_WORLD });
  await assert.rejects(sendCommand({ tabId: 7 }, "DOM.resolveNode", { backendNodeId: 5, executionContextId: 41 }), /isolated world/);
  await assert.rejects(sendCommand({ tabId: 7, sessionId: "S1" }, "DOM.resolveNode", { backendNodeId: 5, executionContextId: 7 }), /isolated world/);
  assert.deepEqual(await sendCommand({ tabId: 7, sessionId: "S1" }, "DOM.resolveNode", { backendNodeId: 5, executionContextId: 41 }), {
    object: { objectId: "o" },
  });
});

test("key events carry no char type and no control character in their text, but the Enter key's carriage return", async () => {
  storeSession("act");
  fake.cdp.set("Input.dispatchKeyEvent", () => ({}));
  for (const params of [
    { type: "char", key: "a", text: "a" },
    { type: "keyDown", key: "a", text: "\n" },
    { type: "keyDown", key: "a", text: "a", unmodifiedText: "\t" },
    { type: "keyDown", key: "a", text: "\r" },
  ]) {
    await assert.rejects(sendCommand({ tabId: 7 }, "Input.dispatchKeyEvent", params), undefined, JSON.stringify(params));
  }
  assert.deepEqual(await sendCommand({ tabId: 7 }, "Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", text: "\r", unmodifiedText: "\r" }), {});
  assert.deepEqual(await sendCommand({ tabId: 7 }, "Input.dispatchKeyEvent", { type: "keyDown", key: "ż", text: "ż" }), {});
});
