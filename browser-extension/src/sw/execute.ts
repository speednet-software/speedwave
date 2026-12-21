import { goTo, type BrowseContext } from "./browse.ts";
import type { Deadline } from "./deadline.ts";
import { ISOLATED_WORLD, SELECT_OPTIONS, sendCommand, SNAPSHOT_PARAMS, TEXT_FINGERPRINT, type CdpTarget } from "./debugger.ts";
import type { ActionTarget, Gathered } from "./action-target.ts";
import { focusedNodes } from "./focus.ts";
import type { FrameSessions } from "./frame-sessions.ts";
import { selectedLabels } from "./gather.ts";
import type { OpenDialog, PageWatch, Tracker } from "./page-watch.ts";
import {
  failure,
  hasControlCharacter,
  MAX_OPTION_CHARS,
  MAX_OPTIONS,
  type ActionArgs,
  type ActionEffect,
  type ErrorCode,
  type Key,
  type OpResult,
} from "./protocol.ts";
import { redactSecrets } from "./secrets.ts";
import { actionFailure, confirmRead, describeTab, event, notify } from "./session.ts";
import { childCaptures } from "./read-page.ts";
import { extractPage } from "./text.ts";
import { field, numberField, stringField } from "./unknown.ts";
import type { SessionTab } from "../shared/types.ts";

interface Execution {
  sessionId: string;
  tab: SessionTab;
  action: ActionArgs;
  showActions: boolean;
  watch: PageWatch;
  browse: BrowseContext;
  allowsFrame(origin: string): boolean;
  frames: FrameSessions;
  highlighted: ActionTarget | null;
  check(): Promise<Gathered | ErrorCode>;
}

interface Point {
  x: number;
  y: number;
  pageX: number;
  pageY: number;
}

class Stop extends Error {
  readonly code: ErrorCode;

  constructor(code: ErrorCode) {
    super(code);
    this.code = code;
  }
}

class Input {
  private sent = false;
  private pressed = false;
  private readonly tab: CdpTarget;
  private readonly deadline: Deadline;

  constructor(tab: CdpTarget, deadline: Deadline) {
    this.tab = tab;
    this.deadline = deadline;
  }

  async send(method: "Input.insertText" | "Input.dispatchKeyEvent", params: Record<string, unknown>): Promise<void> {
    const left = this.deadline.left();
    this.sent = true;
    await sendCommand(this.tab, method, params, left);
  }

  async mouse(target: CdpTarget, params: Record<string, unknown>): Promise<void> {
    const left = this.deadline.left();
    this.pressed = true;
    await sendCommand(target, "Input.dispatchMouseEvent", params, left);
  }

  failureCode(cause: ErrorCode): ErrorCode {
    return this.sent ? "INPUT_UNCONFIRMED" : cause;
  }

  errorCode(cause: ErrorCode): ErrorCode {
    return this.pressed ? "INPUT_UNCONFIRMED" : this.failureCode(cause);
  }
}

const SHOW_PAUSE_MS = 300;
const SETTLE_MS = 300;
const INSERT_SETTLE_MS = 50;
const WAIT_LIMIT_MS = 10_000;
const WAIT_POLL_MS = 250;
const HIGHLIGHT = { r: 10, g: 102, b: 194, a: 0.25 };
const OUTLINE = { r: 10, g: 102, b: 194, a: 0.9 };
const MARKER_SIZE = 12;
const KEY_CODES: Record<Key, { code: string; keyCode: number }> = {
  ArrowUp: { code: "ArrowUp", keyCode: 38 },
  ArrowDown: { code: "ArrowDown", keyCode: 40 },
  ArrowLeft: { code: "ArrowLeft", keyCode: 37 },
  ArrowRight: { code: "ArrowRight", keyCode: 39 },
  Escape: { code: "Escape", keyCode: 27 },
  PageUp: { code: "PageUp", keyCode: 33 },
  PageDown: { code: "PageDown", keyCode: 34 },
  Home: { code: "Home", keyCode: 36 },
  End: { code: "End", keyCode: 35 },
  Enter: { code: "Enter", keyCode: 13 },
  Backspace: { code: "Backspace", keyCode: 8 },
  Delete: { code: "Delete", keyCode: 46 },
};

export async function execute(run: Execution): Promise<OpResult> {
  const { action } = run;
  const tabTarget: CdpTarget = { tabId: run.tab.tabId };
  const deadline = run.browse.deadline;
  const pointer = "click" in action || "hover" in action;
  const input = new Input(tabTarget, deadline);
  try {
    if (run.showActions && !("wait" in action) && !("close_tab" in action)) {
      await sendCommand(tabTarget, "Page.bringToFront", {}, deadline.left());
      if (run.highlighted !== null) {
        await highlight(run.highlighted, pointer, deadline).catch(() => undefined);
      }
    } else if (!run.showActions && !("close_tab" in action)) {
      await sendCommand(tabTarget, "Emulation.setFocusEmulationEnabled", { enabled: true }, deadline.left());
    }
    const fresh = await run.check();
    if (typeof fresh === "string") {
      return failure(fresh);
    }
    if (!("wait" in action)) {
      await notify(run.browse.env, run.sessionId, event("action.started", run.tab.ref));
    }
    return await perform(run, fresh, input);
  } catch (error) {
    if (error instanceof Stop) {
      return failure(input.failureCode(error.code));
    }
    return failure(input.errorCode(await actionFailure(run.sessionId, run.tab, error)));
  } finally {
    if (!run.showActions && !("close_tab" in action)) {
      await sendCommand(tabTarget, "Emulation.setFocusEmulationEnabled", { enabled: false }).catch(() => undefined);
    }
  }
}

async function perform(run: Execution, gathered: Gathered, input: Input): Promise<OpResult> {
  const { action, tab } = run;
  if ("wait" in action) {
    return waitFor(run, action.wait);
  }
  if ("dialog_respond" in action) {
    return respond(run, action.dialog_respond);
  }
  if ("navigate" in action) {
    return navigateBy(run, gathered);
  }
  if ("close_tab" in action) {
    return closeTab(tab);
  }
  return withEffects(run, input, gathered.target, async (tracker) => {
    const target = gathered.target;
    if ("press_key" in action) {
      return pressKey(run, input, target, action.press_key.key);
    }
    if (target === null) {
      throw new Stop("NOT_ACTIONABLE");
    }
    if ("click" in action) {
      return click(input, target, action.click.button, action.click.click_count, run.browse.deadline);
    }
    if ("hover" in action) {
      return hover(target, run.browse.deadline);
    }
    if ("type" in action) {
      return typeText(run, input, target, action.type.text);
    }
    if ("select" in action) {
      return select(run, input, target, action.select.values, tracker);
    }
    return upload(
      target,
      action.upload.files.map((f) => f.path),
      run.browse.deadline,
    );
  });
}

async function withEffects(
  run: Execution,
  input: Input,
  target: ActionTarget | null,
  work: (tracker: Tracker) => Promise<string[] | null>,
): Promise<OpResult> {
  const tracker = run.watch.track(run.tab.tabId);
  const deadline = run.browse.deadline;
  try {
    await watchDialogs(run, target);
    const done = work(tracker).then((selected) => ({ selected }));
    done.catch(() => undefined);
    const first = await deadline.wait(Promise.race([done, tracker.dialog.then((dialog) => ({ dialog }))]));
    if ("dialog" in first) {
      return actionResult(run.tab.ref, run.tab.origin, "dialog", null, first.dialog);
    }
    await Promise.race([tracker.navigation, sleep(SETTLE_MS)]);
    const effect: ActionEffect = tracker.newTab ? "new_tab" : tracker.navigated ? "navigated" : "none";
    const live = await describeTab(run.tab.tabId, deadline.left());
    const refused = await confirmRead(run.sessionId, run.tab.ref, live.origin, run.browse.env, true);
    if (refused !== null || live.origin === null) {
      return failure(input.failureCode(refused ?? "TAB_NOT_IN_SESSION"));
    }
    return actionResult(run.tab.ref, live.origin, effect, first.selected, null);
  } finally {
    tracker.stop();
  }
}

async function watchDialogs(run: Execution, target: ActionTarget | null): Promise<void> {
  await sendCommand({ tabId: run.tab.tabId }, "Page.enable", {}, run.browse.deadline.left());
  if (target?.session.sessionId !== undefined) {
    await sendCommand(target.session, "Page.enable", {}, run.browse.deadline.left());
  }
}

function actionResult(tab: string, origin: string, effect: ActionEffect, selected: string[] | null, dialog: OpenDialog | null): OpResult {
  return { result: { tab, origin, effect, selected, dialog: dialog?.type ?? null }, error: null };
}

async function highlight(target: ActionTarget, marker: boolean, deadline: Deadline): Promise<void> {
  const session = target.session;
  await sendCommand(session, "DOM.enable", {}, deadline.left());
  try {
    await sendCommand(session, "Overlay.enable", {}, deadline.left());
    const at = await point(target, deadline);
    await sendCommand(
      session,
      "Overlay.highlightNode",
      { backendNodeId: target.node, highlightConfig: { showInfo: false, contentColor: HIGHLIGHT, borderColor: OUTLINE } },
      deadline.left(),
    );
    if (marker) {
      await sendCommand(
        session,
        "Overlay.highlightRect",
        {
          x: Math.round(at.x - MARKER_SIZE / 2),
          y: Math.round(at.y - MARKER_SIZE / 2),
          width: MARKER_SIZE,
          height: MARKER_SIZE,
          color: OUTLINE,
          outlineColor: OUTLINE,
        },
        deadline.left(),
      );
    }
    await sleep(SHOW_PAUSE_MS);
  } finally {
    await sendCommand(session, "Overlay.hideHighlight", {}).catch(() => undefined);
    await sendCommand(session, "Overlay.disable", {}).catch(() => undefined);
    await sendCommand(session, "DOM.disable", {}).catch(() => undefined);
  }
}

async function click(input: Input, target: ActionTarget, button: "left" | "right", count: number, deadline: Deadline): Promise<null> {
  const at = await aim(target, deadline);
  const mouse = (type: string, clickCount: number): Promise<void> => input.mouse(target.session, { type, x: at.x, y: at.y, button, clickCount });
  for (let clickCount = 1; clickCount <= count; clickCount++) {
    await mouse("mousePressed", clickCount);
    if (!(await hits(target, at, deadline))) {
      throw new Stop("TARGET_CHANGED");
    }
    await mouse("mouseReleased", clickCount);
  }
  return null;
}

async function hover(target: ActionTarget, deadline: Deadline): Promise<null> {
  const at = await aim(target, deadline);
  await sendCommand(target.session, "Input.dispatchMouseEvent", { type: "mouseMoved", x: at.x, y: at.y }, deadline.left());
  return null;
}

async function aim(target: ActionTarget, deadline: Deadline): Promise<Point> {
  const at = await point(target, deadline);
  if (!(await hits(target, at, deadline))) {
    throw new Stop("TARGET_OBSCURED");
  }
  return at;
}

async function point(target: ActionTarget, deadline: Deadline): Promise<Point> {
  const session = target.session;
  await sendCommand(session, "DOM.scrollIntoViewIfNeeded", { backendNodeId: target.node }, deadline.left());
  const quads = field(await sendCommand(session, "DOM.getContentQuads", { backendNodeId: target.node }, deadline.left()), "quads");
  const viewport = field(await sendCommand(session, "Page.getLayoutMetrics", {}, deadline.left()), "cssLayoutViewport");
  const width = numberField(viewport, "clientWidth") ?? 0;
  const height = numberField(viewport, "clientHeight") ?? 0;
  const pageX = numberField(viewport, "pageX") ?? 0;
  const pageY = numberField(viewport, "pageY") ?? 0;
  for (const quad of Array.isArray(quads) ? quads : []) {
    const xs = [0, 2, 4, 6].map((i) => (Array.isArray(quad) ? Number(quad[i]) : NaN));
    const ys = [1, 3, 5, 7].map((i) => (Array.isArray(quad) ? Number(quad[i]) : NaN));
    const x = Math.round(xs.reduce((a, b) => a + b, 0) / 4);
    const y = Math.round(ys.reduce((a, b) => a + b, 0) / 4);
    if (Number.isFinite(x) && Number.isFinite(y) && x >= 0 && y >= 0 && x < width && y < height) {
      return { x, y, pageX, pageY };
    }
  }
  throw new Stop("NOT_ACTIONABLE");
}

async function hits(target: ActionTarget, at: Point, deadline: Deadline): Promise<boolean> {
  const hit = await sendCommand(
    target.session,
    "DOM.getNodeForLocation",
    { x: Math.floor(at.x + at.pageX), y: Math.floor(at.y + at.pageY), includeUserAgentShadowDOM: false, ignorePointerEventsNone: true },
    deadline.left(),
  );
  const node = numberField(hit, "backendNodeId");
  return node !== null && target.hitArea.has(node);
}

async function typeText(run: Execution, input: Input, target: ActionTarget, text: string): Promise<null> {
  const native = target.tag === "INPUT" || target.tag === "TEXTAREA";
  if (!native && hasControlCharacter(text)) {
    throw new Stop("NOT_ACTIONABLE");
  }
  await focus(run, target);
  if (native) {
    await input.send("Input.insertText", { text });
    return null;
  }
  const took = await insertionCheck(target, run.browse.deadline);
  await input.send("Input.insertText", { text });
  await sleep(INSERT_SETTLE_MS);
  if (!(await took())) {
    await typeKeys(run, input, target, text);
  }
  return null;
}

async function focus(run: Execution, target: ActionTarget): Promise<void> {
  await sendCommand(target.session, "DOM.focus", { backendNodeId: target.node }, run.browse.deadline.left());
  if (!(await onlyFocus(run, target))) {
    throw new Stop("NOT_ACTIONABLE");
  }
}

async function onlyFocus(run: Execution, target: ActionTarget | null): Promise<boolean> {
  const hits = await focusedNodes(run.tab.tabId, run.frames, () => run.browse.deadline.left());
  if (target === null) {
    return hits.length === 0;
  }
  const [hit] = hits;
  return hits.length === 1 && hit !== undefined && hit.node === target.node && hit.session.sessionId === target.session.sessionId;
}

async function insertionCheck(target: ActionTarget, deadline: Deadline): Promise<() => Promise<boolean>> {
  const before = await axValue(target, deadline);
  if (before !== null) {
    return async () => {
      const after = await axValue(target, deadline);
      if (after === null) {
        throw new Stop("NOT_ACTIONABLE");
      }
      return after !== before;
    };
  }
  const shown = await textFingerprint(target, deadline);
  return async () => (await textFingerprint(target, deadline)) !== shown;
}

async function axValue(target: ActionTarget, deadline: Deadline): Promise<string | null> {
  return stringField(field(await axNode(target, deadline), "value"), "value");
}

async function axNode(target: ActionTarget, deadline: Deadline): Promise<unknown> {
  const tree = await sendCommand(
    target.session,
    "Accessibility.getPartialAXTree",
    { backendNodeId: target.node, fetchRelatives: false },
    deadline.left(),
  );
  const nodes = field(tree, "nodes");
  return Array.isArray(nodes) ? nodes.find((n) => numberField(n, "backendDOMNodeId") === target.node) : undefined;
}

async function textFingerprint(target: ActionTarget, deadline: Deadline): Promise<string> {
  const fingerprint = await callInWorld(target, TEXT_FINGERPRINT, null, deadline);
  if (typeof fingerprint !== "string") {
    throw new Stop("NOT_ACTIONABLE");
  }
  return fingerprint;
}

async function callInWorld(target: ActionTarget, functionDeclaration: string, argument: string[] | null, deadline: Deadline): Promise<unknown> {
  const session = target.session;
  const world = await sendCommand(
    session,
    "Page.createIsolatedWorld",
    { frameId: target.frameId, worldName: ISOLATED_WORLD },
    deadline.left(),
  );
  const executionContextId = numberField(world, "executionContextId");
  if (executionContextId === null) {
    throw new Stop("NOT_ACTIONABLE");
  }
  const resolved = await sendCommand(session, "DOM.resolveNode", { backendNodeId: target.node, executionContextId }, deadline.left());
  const objectId = stringField(field(resolved, "object"), "objectId");
  if (objectId === null) {
    throw new Stop("NOT_ACTIONABLE");
  }
  try {
    const answer = await sendCommand(
      session,
      "Runtime.callFunctionOn",
      { objectId, functionDeclaration, arguments: argument === null ? [] : [{ value: argument }], returnByValue: true },
      deadline.left(),
    );
    return field(field(answer, "result"), "value");
  } finally {
    await sendCommand(session, "Runtime.releaseObject", { objectId }).catch(() => undefined);
  }
}

async function typeKeys(run: Execution, input: Input, target: ActionTarget, text: string): Promise<void> {
  for (const character of text) {
    if (!(await onlyFocus(run, target))) {
      throw new Stop("TARGET_CHANGED");
    }
    await input.send("Input.dispatchKeyEvent", { type: "keyDown", key: character, text: character, unmodifiedText: character });
    await input.send("Input.dispatchKeyEvent", { type: "keyUp", key: character });
  }
}

async function select(run: Execution, input: Input, target: ActionTarget, values: string[], tracker: Tracker): Promise<string[]> {
  const deadline = run.browse.deadline;
  const wanted = values.map((value) => target.options.find((o) => o.value === value || o.label === value));
  if (target.tag !== "SELECT" || wanted.some((o) => o === undefined)) {
    throw new Stop("NOT_ACTIONABLE");
  }
  const labels = wanted.flatMap((o) => (o === undefined ? [] : [o.label]));
  const [only] = labels;
  if (labels.length === 1 && only !== undefined && only !== "" && !hasControlCharacter(only)) {
    await focus(run, target);
    await typeKeys(run, input, target, only);
  }
  let selected = await selectedLabels(target, deadline.left());
  if (!sameSet(selected, labels) && !tracker.navigated) {
    await selectInWorld(target, values, deadline);
    selected = await selectedLabels(target, deadline.left());
  }
  if (selected === null || !sameSet(selected, labels)) {
    throw new Stop("NOT_ACTIONABLE");
  }
  return selected.slice(0, MAX_OPTIONS).map((label) => [...redactSecrets(label)].slice(0, MAX_OPTION_CHARS).join(""));
}

function sameSet(selected: string[] | null, wanted: string[]): boolean {
  return selected !== null && selected.length === wanted.length && wanted.every((label) => selected.includes(label));
}

async function selectInWorld(target: ActionTarget, values: string[], deadline: Deadline): Promise<void> {
  if ((await callInWorld(target, SELECT_OPTIONS, values, deadline)) !== true) {
    throw new Stop("NOT_ACTIONABLE");
  }
}

async function pressKey(run: Execution, input: Input, target: ActionTarget | null, key: Key): Promise<null> {
  if (!(await onlyFocus(run, target))) {
    throw new Stop("TARGET_CHANGED");
  }
  const { code, keyCode } = KEY_CODES[key];
  const down =
    key === "Enter"
      ? { type: "keyDown", key, code, windowsVirtualKeyCode: keyCode, text: "\r", unmodifiedText: "\r" }
      : { type: "rawKeyDown", key, code, windowsVirtualKeyCode: keyCode };
  await input.send("Input.dispatchKeyEvent", down);
  await input.send("Input.dispatchKeyEvent", { type: "keyUp", key, code, windowsVirtualKeyCode: keyCode });
  return null;
}

async function upload(target: ActionTarget, files: string[], deadline: Deadline): Promise<null> {
  if (target.tag !== "INPUT" || target.inputType !== "file") {
    throw new Stop("NOT_ACTIONABLE");
  }
  await sendCommand(target.session, "DOM.setFileInputFiles", { files, backendNodeId: target.node }, deadline.left());
  return null;
}

async function waitFor(run: Execution, wait: { ms: number | null; text: string | null; navigation: boolean | null }): Promise<OpResult> {
  const met =
    wait.ms !== null
      ? await sleep(wait.ms).then(() => true)
      : wait.text !== null
        ? await textAppears(run, wait.text)
        : await navigates(run);
  return { result: { tab: run.tab.ref, met }, error: null };
}

async function navigates(run: Execution): Promise<boolean> {
  const tracker = run.watch.track(run.tab.tabId);
  try {
    await sendCommand({ tabId: run.tab.tabId }, "Page.enable", {}, run.browse.deadline.left());
    return await Promise.race([tracker.navigation.then(() => true), sleep(WAIT_LIMIT_MS).then(() => false)]);
  } finally {
    tracker.stop();
  }
}

async function textAppears(run: Execution, text: string): Promise<boolean> {
  const wanted = text.toLowerCase();
  const until = Date.now() + WAIT_LIMIT_MS;
  const tabTarget: CdpTarget = { tabId: run.tab.tabId };
  for (;;) {
    const deadline = run.browse.deadline;
    await run.frames.arm(run.tab.tabId, deadline.left());
    const snapshot = await sendCommand(tabTarget, "DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS, deadline.left());
    const children = await childCaptures(run.tab.tabId, run.frames, deadline.left());
    const captures = [{ snapshot, url: null }, ...children.map((c) => c.capture)];
    if (extractPage(captures, new Set(), run.allowsFrame).text.toLowerCase().includes(wanted)) {
      return true;
    }
    if (Date.now() + WAIT_POLL_MS > until) {
      return false;
    }
    await sleep(WAIT_POLL_MS);
  }
}

async function respond(run: Execution, answer: { accept: boolean; prompt_text: string | null }): Promise<OpResult> {
  const dialog = run.watch.dialog(run.tab.tabId);
  if (dialog === null) {
    return failure("NOT_ACTIONABLE");
  }
  const session: CdpTarget = dialog.sessionId === null ? { tabId: run.tab.tabId } : { tabId: run.tab.tabId, sessionId: dialog.sessionId };
  const params = answer.prompt_text === null ? { accept: answer.accept } : { accept: answer.accept, promptText: answer.prompt_text };
  await sendCommand(session, "Page.handleJavaScriptDialog", params, run.browse.deadline.left());
  run.watch.dialogClosed(run.tab.tabId);
  return actionResult(run.tab.ref, run.tab.origin, "none", null, dialog);
}

async function navigateBy(run: Execution, gathered: Gathered): Promise<OpResult> {
  const action = run.action;
  if (!("navigate" in action)) {
    return failure("INTERNAL");
  }
  const url = gathered.destinationUrl ?? "";
  const to = action.navigate.history === null ? { url } : { url, entry: gathered.historyEntry };
  const tracker = run.watch.track(run.tab.tabId);
  try {
    await watchDialogs(run, null);
    const done = goTo(run.sessionId, run.tab, to, run.browse);
    done.catch(() => undefined);
    const first = await Promise.race([done, tracker.dialog.then((dialog) => ({ dialog }))]);
    if (first !== null && typeof first === "object" && "dialog" in first) {
      return actionResult(run.tab.ref, run.tab.origin, "dialog", null, first.dialog);
    }
    return first;
  } finally {
    tracker.stop();
  }
}

async function closeTab(tab: SessionTab): Promise<OpResult> {
  try {
    await chrome.tabs.remove(tab.tabId);
  } catch {
    return failure("TAB_UNAVAILABLE");
  }
  return { result: { tab: tab.ref }, error: null };
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}
