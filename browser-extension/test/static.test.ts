import assert from "node:assert/strict";
import { test } from "node:test";
import { CDP_EVENTS, CDP_METHODS } from "../src/sw/debugger.ts";
import { FORBIDDEN, sourceFiles } from "./support/source.ts";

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

test("connectNative is used only in src/sw/native.ts", () => {
  const users = files.filter(({ text }) => /connectNative/.test(text)).map((f) => f.path);
  assert.deepEqual(users, ["src/sw/native.ts"]);
});

test("the CDP method and event allowlists are pinned and every CDP name in the source is on them", () => {
  assert.deepEqual(
    [...CDP_METHODS],
    [
      "Target.getTargetInfo",
      "DOMSnapshot.captureSnapshot",
      "Target.setAutoAttach",
      "Page.getFrameTree",
      "Page.getLayoutMetrics",
      "Page.captureScreenshot",
    ],
  );
  assert.deepEqual([...CDP_EVENTS], ["Target.attachedToTarget", "Target.detachedFromTarget"]);
  const named = new Set<string>();
  for (const { text } of files) {
    for (const match of text.matchAll(/["'`]([A-Z][A-Za-z]+\.[a-z][A-Za-z]+)["'`]/g)) {
      named.add(match[1] ?? "");
    }
  }
  assert.deepEqual([...named].sort(), [...CDP_METHODS, ...CDP_EVENTS].sort());
});

test("the source reads no DOM, accessibility or runtime domain, no form values and never pierces", () => {
  const banned: [string, RegExp][] = [
    ["pierce", /pierce/i],
    ["DOM domain", /\bDOM\.[A-Za-z]/],
    ["getDocument", /getDocument/],
    ["inputValue", /inputValue/],
    ["textValue", /textValue/],
    ["Accessibility domain", /\bAccessibility\./],
    ["Runtime domain", /\bRuntime\.[a-z]/],
  ];
  for (const { path, text } of files) {
    for (const [name, pattern] of banned) {
      assert.doesNotMatch(text, pattern, `${name} in ${path}`);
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
