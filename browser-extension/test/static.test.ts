import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BROWSE_CDP_METHODS, CDP_EVENTS, CDP_METHODS, VIEW_CDP_METHODS } from "../src/sw/debugger.ts";
import { FORBIDDEN, ROOT, sourceFiles } from "./support/source.ts";

const files = sourceFiles();

test("source has no remote code, network APIs, HTML sinks or tab navigation APIs", () => {
  assert.ok(files.length > 5);
  for (const { path, text } of files) {
    for (const [name, pattern] of FORBIDDEN) {
      assert.doesNotMatch(text, pattern, `${name} in ${path}`);
    }
  }
});

test("chrome.debugger is used only in src/sw/debugger.ts", () => {
  const users = files.filter(({ text }) => /chrome\s*\.\s*debugger\b|\[\s*["'`]debugger["'`]\s*\]/.test(text)).map((f) => f.path);
  assert.deepEqual(users, ["src/sw/debugger.ts"]);
  for (const { path, text } of files) {
    if (path !== "src/sw/debugger.ts") {
      assert.doesNotMatch(text, /\bdebugger\s*\.\s*(attach|detach|sendCommand|onDetach|onEvent|getTargets)\b/, path);
      assert.doesNotMatch(text, /^\s*debugger\s*;?\s*$/m, path);
    }
  }
});

test("chrome.action is used only in src/sw/badge.ts and only to set the badge text, its color and the title", () => {
  const users = files.filter(({ text }) => /\baction\s*\.\s*\w+/.test(text) && /chrome\s*\.\s*action\b/.test(text));
  assert.deepEqual(
    users.map((f) => f.path),
    ["src/sw/badge.ts"],
  );
  const calls = [...(users[0]?.text ?? "").matchAll(/chrome\s*\.\s*action\s*\.\s*(\w+)/g)].map((m) => m[1]);
  assert.deepEqual([...new Set(calls)], ["setBadgeText", "setBadgeBackgroundColor", "setTitle"]);
});

test("chrome.tabs.create is used only by openTab in src/sw/browse.ts, for an inactive blank tab without an opener", () => {
  const users = files.filter(({ text }) => /\btabs\s*\.\s*create\b/.test(text));
  assert.deepEqual(
    users.map((f) => f.path),
    ["src/sw/browse.ts"],
  );
  const calls = [...(users[0]?.text ?? "").matchAll(/\btabs\s*\.\s*create\s*\(([^)]*)\)/g)].map((m) => m[1]);
  assert.deepEqual(calls, ['{ windowId: source.windowId, active: false, url: "about:blank" }']);
});

test("connectNative is used only in src/sw/native.ts", () => {
  const users = files.filter(({ text }) => /connectNative/.test(text)).map((f) => f.path);
  assert.deepEqual(users, ["src/sw/native.ts"]);
});

test("the CDP method and event allowlists are pinned and every CDP name in the source is on them", () => {
  assert.deepEqual(
    [...VIEW_CDP_METHODS],
    [
      "Target.getTargetInfo",
      "DOMSnapshot.captureSnapshot",
      "Target.setAutoAttach",
      "Page.getFrameTree",
      "Page.getLayoutMetrics",
      "Page.captureScreenshot",
      "DOM.getFrameOwner",
      "DOM.getBoxModel",
    ],
  );
  assert.deepEqual(
    [...BROWSE_CDP_METHODS],
    [
      "Page.enable",
      "Page.navigate",
      "Fetch.enable",
      "Fetch.disable",
      "Fetch.continueRequest",
      "Fetch.failRequest",
      "Input.dispatchMouseEvent",
    ],
  );
  assert.deepEqual(
    CDP_METHODS.slice(VIEW_CDP_METHODS.length + BROWSE_CDP_METHODS.length),
    [
      "Page.bringToFront",
      "Page.handleJavaScriptDialog",
      "Page.getNavigationHistory",
      "Page.navigateToHistoryEntry",
      "Page.reload",
      "Page.createIsolatedWorld",
      "DOM.enable",
      "DOM.disable",
      "DOM.scrollIntoViewIfNeeded",
      "DOM.getContentQuads",
      "DOM.getNodeForLocation",
      "DOM.focus",
      "DOM.setFileInputFiles",
      "DOM.resolveNode",
      "Overlay.enable",
      "Overlay.disable",
      "Overlay.highlightNode",
      "Overlay.highlightRect",
      "Overlay.hideHighlight",
      "Emulation.setFocusEmulationEnabled",
      "Input.dispatchKeyEvent",
      "Input.insertText",
      "Accessibility.getPartialAXTree",
      "Accessibility.getFullAXTree",
      "Runtime.callFunctionOn",
      "Runtime.releaseObject",
    ],
  );
  assert.deepEqual(CDP_METHODS.slice(0, VIEW_CDP_METHODS.length + BROWSE_CDP_METHODS.length), [...VIEW_CDP_METHODS, ...BROWSE_CDP_METHODS]);
  assert.deepEqual(
    [...CDP_EVENTS],
    [
      "Target.attachedToTarget",
      "Target.detachedFromTarget",
      "Fetch.requestPaused",
      "Page.frameNavigated",
      "Page.loadEventFired",
      "Page.downloadWillBegin",
      "Page.javascriptDialogOpening",
      "Page.javascriptDialogClosed",
    ],
  );
  const named = new Set<string>();
  for (const { text } of files) {
    for (const match of text.matchAll(/["'`]([A-Z][A-Za-z]+\.[a-z][A-Za-z]+)["'`]/g)) {
      named.add(match[1] ?? "");
    }
  }
  assert.deepEqual([...named].sort(), [...CDP_METHODS, ...CDP_EVENTS].sort());
});

test("sendCommand checks the allowlist, the level and the parameters before it calls chrome.debugger", () => {
  const source = files.find((f) => f.path === "src/sw/debugger.ts")?.text ?? "";
  const start = source.indexOf("export async function sendCommand(");
  const body = source.slice(start, source.indexOf("\n}\n", start));
  const call = body.indexOf("chrome.debugger.sendCommand");
  assert.ok(call > 0);
  for (const check of ["CDP_METHODS", "neededLevel(method, params)", "reaches(", "checkParams(method, params, "]) {
    assert.ok(body.indexOf(check) > 0 && body.indexOf(check) < call, check);
  }
  assert.equal(source.match(/chrome\.debugger\.sendCommand/g)?.length, 1);
});

test("the DOM, accessibility, overlay and runtime domains are named only by the act modules and the screenshot's frame geometry, form values are read only to classify and to keep secret-shaped fields painted, and nothing pierces", () => {
  const actModules = ["src/sw/debugger.ts", "src/sw/execute.ts", "src/sw/focus.ts", "src/sw/gather.ts", "src/sw/world.ts"];
  const screenshot = files.find((f) => f.path === "src/sw/screenshot.ts")?.text ?? "";
  assert.deepEqual([...new Set(screenshot.match(/\bDOM\.[A-Za-z]+/g))], ["DOM.getFrameOwner", "DOM.getBoxModel"]);
  const geometryUsers = files.filter(({ text }) => /\bDOM\.(getFrameOwner|getBoxModel)\b/.test(text)).map((f) => f.path);
  assert.deepEqual(geometryUsers.sort(), ["src/sw/debugger.ts", "src/sw/focus.ts", "src/sw/gather.ts", "src/sw/screenshot.ts"]);
  const banned: [string, RegExp, readonly string[]][] = [
    ["pierce", /pierce/i, []],
    ["getDocument", /getDocument/, []],
    ["textValue", /textValue/, ["src/sw/form-fields.ts"]],
    ["inputValue", /inputValue/, ["src/sw/form-fields.ts"]],
    ["DOM domain", /\bDOM\.[A-Za-z]/, [...actModules, "src/sw/screenshot.ts"]],
    ["Accessibility domain", /\bAccessibility\./, actModules],
    ["Overlay domain", /\bOverlay\./, actModules],
    ["Runtime domain", /\bRuntime\.[a-z]/, actModules],
  ];
  for (const { path, text } of files) {
    for (const [name, pattern, allowed] of banned) {
      if (!allowed.includes(path)) {
        assert.doesNotMatch(text, pattern, `${name} in ${path}`);
      }
    }
  }
});

test("the CDP event listener handles the allowlisted events only and returns before reading params", () => {
  const source = files.find((f) => f.path === "src/sw/debugger.ts")?.text ?? "";
  assert.equal(source.match(/onEvent\.addListener/g)?.length, 1);
  const start = source.indexOf("onEvent.addListener");
  const body = source.slice(source.indexOf("=> {", start));
  assert.ok(body.indexOf("CDP_EVENTS") > 0);
  assert.ok(body.indexOf("CDP_EVENTS") < body.indexOf("params"), "the event name check comes before params");
});

test("the panel builds DOM with createElement and textContent only", () => {
  const panel = files.filter((f) => f.path.startsWith("src/panel/"));
  assert.ok(panel.length > 0);
  for (const { path, text } of panel) {
    assert.doesNotMatch(text, /\.setAttribute\s*\(\s*["'`](on|style|src|href)/, path);
    assert.doesNotMatch(text, /\bcreateContextualFragment\b|\bDOMParser\b|\bsrcdoc\b/, path);
  }
});

test("the panel shows the session controls and never claims the agent is safe", () => {
  const panel = files.filter((f) => f.path.startsWith("src/panel/")).map((f) => f.text).join("\n");
  for (const text of [
    "Add this tab",
    "Add this tab to ${",
    "No project in Speedwave Desktop has the browser integration on.",
    "The project in Speedwave Desktop changed.",
    '"Pause"',
    '"Resume"',
    '"End session"',
    "End the session?",
    "The agent loses access to these tabs. The tabs stay open and leave the Speedwave group.",
    "Remove ${name} from the session",
    '"Add"',
    "Paused by another extension",
    "Add tabs to the Speedwave: ",
    "Check again",
    "Waiting for your decision",
    "Read the site name before you approve.",
    '"Allow and add to project"',
    '"Deny for this session"',
    "on the site list of ${projectLabel}",
    "The agent built the address below; it can carry data from the conversation. Read it before you approve.",
    "Cancel was pressed on the browser's debugging bar",
    "A download started while the agent was working was cancelled. If you started it, start it again.",
  ]) {
    assert.ok(panel.includes(text), text);
  }
  for (const text of [panel, readFileSync(join(ROOT, "public", "panel.html"), "utf8")]) {
    assert.doesNotMatch(text, /\bsafe|\bsecure|\bprotects?\b/i);
  }
});

test("each vocabulary list names a term once", () => {
  const source = readFileSync(join(ROOT, "src/sw/vocabulary.ts"), "utf8");
  for (const [, name, body] of source.matchAll(/^const (\w+) = \[([\s\S]*?)\];/gm)) {
    const terms = [...(body ?? "").matchAll(/"([^"]*)"/g)].map((m) => m[1]);
    assert.deepEqual(
      terms.filter((term, i) => terms.indexOf(term) !== i),
      [],
      `${name}`,
    );
  }
});
