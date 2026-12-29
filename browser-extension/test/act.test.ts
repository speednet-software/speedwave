import assert from "node:assert/strict";
import { inspect } from "node:util";
import { afterEach, beforeEach, test } from "node:test";
import { commitAction } from "../src/sw/act.ts";
import { actionDigest } from "../src/sw/action-digest.ts";
import { base64urlDecode, base64urlEncode } from "../src/sw/bytes.ts";
import { createController, type Controller, type ControllerDeps } from "../src/sw/controller.ts";
import { generateEcdhKeyPair, randomBytes } from "../src/sw/crypto.ts";
import { BROWSE_CDP_METHODS, CDP_METHODS, SELECT_CONTENTS, SELECT_OPTIONS, TEXT_FINGERPRINT, VIEW_CDP_METHODS, VISIBILITY_STATE } from "../src/sw/debugger.ts";
import { FrameSessions } from "../src/sw/frame-sessions.ts";
import { PageWatch } from "../src/sw/page-watch.ts";
import { serialized } from "../src/sw/session.ts";
import { MAX_FRAME_ORIGINS, type Bodies } from "../src/sw/protocol.ts";
import type { ActState, LinkStatus, SessionState } from "../src/shared/types.ts";
import { domSnapshot, type DomNode } from "./support/dom.ts";
import { FAKE_JPEG, RecordingCanvas } from "./support/fake-canvas.ts";
import { installFakeChrome, MemoryKeyStore, waitFor, type CdpCall, type FakeChrome } from "./support/fake-chrome.ts";
import { FakeDesktop } from "./support/fake-desktop.ts";

const EXTENSION_ORIGIN = "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda/";
const PAGE_URL = "https://example.com/page";
const SITES = { mode: "list", rules: ["https://example.com", "*.example.org"] } as const;

let fake: FakeChrome;
let keyStore: MemoryKeyStore;
let controller: Controller;
let canvas: RecordingCanvas;
let now = 1_000_000;

interface Ax {
  role: string;
  name: string;
  value?: string;
}

interface Stage {
  ax: Record<number, Ax>;
  focused: number | null;
  hit: (() => number) | null;
  aimed: number;
  onRelease: ((call: CdpCall) => Promise<unknown>) | null;
}

let stage: Stage;

function testController(extra: Partial<ControllerDeps> = {}): Controller {
  return createController({
    channel: "dev",
    browser: { brand: "Google Chrome", major: 159 },
    keyStore,
    randomBytes,
    generateKeyPair: generateEcdhKeyPair,
    canvas,
    now: () => now,
    ...extra,
  });
}

beforeEach(() => {
  fake = installFakeChrome();
  keyStore = new MemoryKeyStore();
  canvas = new RecordingCanvas();
  now = 1_000_000;
  controller = testController();
  fake.onRemoved.addListener((tabId) => void controller.tabRemoved(tabId));
  fake.onUpdated.addListener((tabId, change) => void controller.tabUpdated(tabId, change));
  fake.onCreated.addListener((tab) => void controller.tabCreated(tab.id, tab.openerTabId));
  stage = { ax: {}, focused: null, hit: null, aimed: -1, onRelease: null };
  installPage();
});

afterEach(async () => {
  while (controller.link !== null && !controller.link.isClosed) {
    await controller.link.close();
  }
  fake.failPendingCommands();
  await new Promise((resolve) => setTimeout(resolve, 5));
  await serialized(async () => undefined);
});

function status(): LinkStatus {
  return (fake.session.data.get("link") as LinkStatus | undefined) ?? { state: "disconnected", code: null, expiresAt: null, error: null };
}

function session(): SessionState | null {
  return (fake.session.data.get("session") as SessionState | undefined) ?? null;
}

function latestDesktop(options: Partial<ConstructorParameters<typeof FakeDesktop>[1]> = {}): FakeDesktop {
  const connection = fake.nativeConnections.at(-1);
  assert.ok(connection !== undefined);
  const desktop = new FakeDesktop(connection.hostEnd, { extensionOrigin: EXTENSION_ORIGIN, ...options });
  desktop.hello();
  return desktop;
}

async function actSession(options: { showActions?: boolean; pages?: boolean; screenSites?: string[]; capabilities?: string[] } = {}): Promise<FakeDesktop> {
  await controller.start();
  latestDesktop();
  await waitFor(() => status().state === "unpaired");
  await controller.handlePanelRequest({ cmd: "pair" });
  const desktop = latestDesktop({ pairingWindowOpen: true, capabilities: options.capabilities ?? [] });
  await waitFor(() => status().state === "code");
  assert.ok(desktop.confirm(status().code ?? ""));
  await waitFor(() => status().state === "ready" && fake.session.data.has("active_project"));
  fake.addTab({ id: 7, active: true, url: PAGE_URL, title: "Example page" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave", null, { level: "act", sites: SITES });
  await waitFor(() => desktop.events.length === 1);
  if (options.pages !== false) {
    const flags = options.screenSites === undefined ? {} : { work_from_screenshots: options.screenSites };
    desktop.send("session.pages", { sensitive_pages: [], show_actions: options.showActions ?? true, ...flags }, { session: "s1" });
    await waitFor(() => session()?.sensitivePages !== null);
  }
  return desktop;
}

function installPage(): void {
  const staged: readonly string[] = [...VIEW_CDP_METHODS, ...BROWSE_CDP_METHODS];
  for (const method of CDP_METHODS.filter((m) => !staged.includes(m))) {
    fake.cdp.set(method, () => ({}));
  }
  const axNode = (id: number): Record<string, unknown> => {
    const facts = stage.ax[id] ?? { role: "generic", name: "" };
    return {
      nodeId: String(id),
      ignored: false,
      backendDOMNodeId: id,
      role: { type: "role", value: facts.role },
      name: { type: "computedString", value: facts.name },
      ...(facts.value === undefined ? {} : { value: { type: "string", value: facts.value } }),
      properties: stage.focused === id ? [{ name: "focused", value: { type: "boolean", value: true } }] : [],
    };
  };
  fake.cdp.set("Accessibility.getPartialAXTree", (call) => ({ nodes: [axNode(Number(call.params["backendNodeId"]))] }));
  fake.cdp.set("Accessibility.getFullAXTree", (call) =>
    call.sessionId === undefined && stage.focused !== null ? { nodes: [axNode(stage.focused)] } : { nodes: [] },
  );
  fake.cdp.set("DOM.focus", (call) => {
    stage.focused = Number(call.params["backendNodeId"]);
    return {};
  });
  fake.cdp.set("DOM.getContentQuads", (call) => {
    stage.aimed = Number(call.params["backendNodeId"]);
    return { quads: [[0, 0, 20, 0, 20, 10, 0, 10]] };
  });
  fake.cdp.set("Page.getLayoutMetrics", () => ({ cssLayoutViewport: { clientWidth: 100, clientHeight: 50 } }));
  fake.cdp.set("DOM.getNodeForLocation", () => ({ backendNodeId: stage.hit === null ? stage.aimed : stage.hit(), frameId: "main" }));
  fake.cdp.set("Input.dispatchMouseEvent", (call) =>
    call.params["type"] === "mouseReleased" && stage.onRelease !== null ? stage.onRelease(call) : {},
  );
  fake.cdp.set("Page.getNavigationHistory", () => ({
    currentIndex: 1,
    entries: [
      { id: 11, url: "https://example.com/previous", title: "", transitionType: "link" },
      { id: 12, url: PAGE_URL, title: "", transitionType: "link" },
    ],
  }));
}

function page(...body: DomNode[]): void {
  fake.snapshots.set(7, domSnapshot({ url: PAGE_URL, body }));
}

async function readPage(desktop: FakeDesktop): Promise<string> {
  const read = await result(desktop, desktop.call("s1", "read_page", "t1"));
  return String((read["result"] as Record<string, unknown>)["text"]);
}

async function result(desktop: FakeDesktop, id: string): Promise<Record<string, unknown>> {
  await waitFor(() => desktop.results.has(id), 15_000);
  return desktop.results.get(id) ?? {};
}

async function prepared(desktop: FakeDesktop, id: string): Promise<Bodies["op.prepared"]> {
  await waitFor(() => desktop.prepared.has(id));
  return desktop.prepared.get(id) as unknown as Bodies["op.prepared"];
}

async function prepare(
  desktop: FakeDesktop,
  action: Record<string, unknown>,
  prepareId = "p1",
  ttl = 60_000,
): Promise<Bodies["op.prepared"]> {
  return prepared(desktop, desktop.prepare("s1", "t1", action, prepareId, ttl));
}

async function commit(desktop: FakeDesktop, report: Bodies["op.prepared"]): Promise<Record<string, unknown>> {
  return result(desktop, desktop.commit("s1", report.prepare_id, report.report?.action_digest ?? ""));
}

function inputs(): CdpCall[] {
  return fake.cdpCalls.filter(
    (c) =>
      c.method.startsWith("Input.") ||
      c.method === "DOM.setFileInputFiles" ||
      (c.method === "Runtime.callFunctionOn" && c.params["functionDeclaration"] !== VISIBILITY_STATE),
  );
}

function pageEnabled(sessionId: string | undefined): boolean {
  return fake.cdpCalls.some((c) => c.method === "Page.enable" && c.tabId === 7 && c.sessionId === sessionId);
}

function methods(from: number): string[] {
  return fake.cdpCalls.slice(from).map((c) => c.method);
}

const SAVE_PAGE: DomNode[] = [
  ["BUTTON", { $id: 31 }, "Save changes"],
  ["BUTTON", { $id: 32 }, "Cancel"],
];

async function savePage(options: { showActions?: boolean; capabilities?: string[] } = {}): Promise<FakeDesktop> {
  const desktop = await actSession(options);
  page(...SAVE_PAGE);
  stage.ax = { 31: { role: "button", name: "Save changes" }, 32: { role: "button", name: "Cancel" } };
  assert.equal(await readPage(desktop), "[Save changes](#e1)[Cancel](#e2)");
  return desktop;
}

const CLICK_SAVE = { click: { element: "e1", button: "left", click_count: 1 } };

test("op.prepare classifies a click and binds the report to the action digest of the prepare Desktop sent", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, CLICK_SAVE);
  assert.equal(report.error, null);
  assert.deepEqual(
    { ...report.report, basis_digest: "", action_digest: "" },
    {
      kind: "submit",
      user_step: null,
      top_origin: "https://example.com",
      frame_origin: "https://example.com",
      destination_origin: null,
      basis_digest: "",
      action_digest: "",
    },
  );
  const body: Bodies["op.prepare"] = { prepare_id: "p1", tab: "t1", action: CLICK_SAVE as Bodies["op.prepare"]["action"], ttl_ms: 60_000 };
  const basis = base64urlDecode(report.report?.basis_digest ?? "") ?? new Uint8Array();
  const digest = Buffer.from(await actionDigest("s1", body, basis)).toString("base64url");
  assert.equal(report.report?.action_digest, digest);
  assert.deepEqual(inputs(), []);
});

test("a commit without a prepare, with another digest or after the prepare expired sends no input event", async () => {
  const desktop = await savePage();
  const from = fake.cdpCalls.length;
  assert.deepEqual(await result(desktop, desktop.commit("s1", "never", Buffer.alloc(32).toString("base64url"))), {
    result: null,
    error: "NOT_PREPARED",
  });
  const report = await prepare(desktop, CLICK_SAVE);
  assert.deepEqual(await result(desktop, desktop.commit("s1", "p1", Buffer.alloc(32, 1).toString("base64url"))), {
    result: null,
    error: "NOT_PREPARED",
  });
  assert.deepEqual(await commit(desktop, report), { result: null, error: "NOT_PREPARED" }, "a refused commit consumes the prepare");
  const late = await prepare(desktop, CLICK_SAVE, "p2", 1_000);
  now += 1_001;
  assert.deepEqual(await commit(desktop, late), { result: null, error: "PREPARE_EXPIRED" });
  const other = await prepare(desktop, CLICK_SAVE, "p3");
  assert.deepEqual(
    await result(
      desktop,
      desktop.send("op.commit", { prepare_id: "p3", action_digest: other.report?.action_digest }, { session: "s2" }).id,
    ),
    {
      result: null,
      error: "NOT_PREPARED",
    },
  );
  assert.deepEqual(inputs(), []);
  assert.ok(!methods(from).some((m) => m.startsWith("Overlay.") || m === "Page.bringToFront"));
});

test("a committed action drops the coordinate frame of the tab's last screenshot", async () => {
  const desktop = await savePage({ capabilities: ["act.screenshots"] });
  const viewport = { pageX: 0, pageY: 0, clientWidth: 100, clientHeight: 50 };
  fake.cdp.set("Page.getLayoutMetrics", () => ({ layoutViewport: viewport, cssLayoutViewport: viewport, cssVisualViewport: { ...viewport, scale: 1, zoom: 1 } }));
  fake.cdp.set("Page.captureScreenshot", () => ({ data: Buffer.from("PNG").toString("base64") }));
  const region = (): Promise<Record<string, unknown>> => result(desktop, desktop.call("s1", "screenshot", "t1", null, { region: [0, 0, 10, 10] }));
  assert.equal((await result(desktop, desktop.call("s1", "screenshot", "t1")))["error"], null);
  assert.equal((await region())["error"], null);
  assert.equal((await commit(desktop, await prepare(desktop, CLICK_SAVE)))["error"], null);
  assert.deepEqual(await region(), { result: null, error: "SCREENSHOT_OUTDATED" });
});

test("a click goes as press and release at the measured point, checked on the target before each, with the tab in front and the target outlined", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, CLICK_SAVE);
  const from = fake.cdpCalls.length;
  const events = desktop.events.length;
  assert.deepEqual(await commit(desktop, report), {
    result: {
      tab: "t1",
      origin: "https://example.com",
      effect: "none",
      selected: null,
      dialog: null,
      target: null,
      length_before: null,
      length_after: null,
    },
    error: null,
  });
  const calls = methods(from);
  assert.ok(calls.indexOf("Page.bringToFront") < calls.indexOf("Overlay.highlightNode"));
  const outline = fake.cdpCalls.find((c) => c.method === "Overlay.highlightNode");
  assert.equal((outline?.params["highlightConfig"] as Record<string, unknown>)["showInfo"], false);
  assert.deepEqual(fake.cdpCalls.find((c) => c.method === "Overlay.highlightRect")?.params, {
    x: 4,
    y: -1,
    width: 12,
    height: 12,
    color: { r: 10, g: 102, b: 194, a: 0.9 },
    outlineColor: { r: 10, g: 102, b: 194, a: 0.9 },
  });
  const tail = calls.slice(calls.indexOf("Overlay.hideHighlight"));
  assert.deepEqual(
    tail.filter((m) => ["DOM.getContentQuads", "DOM.getNodeForLocation", "Input.dispatchMouseEvent"].includes(m)),
    ["DOM.getContentQuads", "DOM.getNodeForLocation", "Input.dispatchMouseEvent", "DOM.getNodeForLocation", "Input.dispatchMouseEvent"],
  );
  assert.deepEqual(
    inputs().map((c) => c.params),
    [
      { type: "mousePressed", x: 10, y: 5, button: "left", clickCount: 1 },
      { type: "mouseReleased", x: 10, y: 5, button: "left", clickCount: 1 },
    ],
  );
  assert.deepEqual(desktop.events.slice(events), [{ kind: "action.started", tab: "t1", origin: null, title: null, blocker: null }]);
  assert.ok(!calls.includes("Emulation.setFocusEmulationEnabled"));
});

test("on a scrolled page the hit test takes the point in document coordinates and the mouse in viewport coordinates", async () => {
  const desktop = await savePage();
  fake.cdp.set("Page.getLayoutMetrics", () => ({ cssLayoutViewport: { clientWidth: 100, clientHeight: 50, pageX: 30.6, pageY: 1200.2 } }));
  for (const [action, id] of [
    [CLICK_SAVE, "p1"],
    [{ hover: { element: "e1" } }, "p2"],
  ] as const) {
    const from = fake.cdpCalls.length;
    assert.equal((await commit(desktop, await prepare(desktop, action, id)))["error"], null);
    const hitTests = fake.cdpCalls.slice(from).filter((c) => c.method === "DOM.getNodeForLocation");
    assert.ok(hitTests.length > 0);
    for (const call of hitTests) {
      assert.deepEqual(call.params, { x: 40, y: 1205, includeUserAgentShadowDOM: false, ignorePointerEventsNone: false });
    }
  }
  assert.deepEqual(
    inputs().map((c) => [c.params["type"], c.params["x"], c.params["y"]]),
    [
      ["mousePressed", 10, 5],
      ["mouseReleased", 10, 5],
      ["mouseMoved", 10, 5],
    ],
  );
});

test("the hit test skips layers that take no pointer events", async () => {
  const desktop = await savePage();
  fake.cdp.set("DOM.getNodeForLocation", (call) => ({
    backendNodeId: call.params["ignorePointerEventsNone"] === false ? stage.aimed : 32,
    frameId: "main",
  }));
  assert.equal((await commit(desktop, await prepare(desktop, CLICK_SAVE)))["error"], null);
  assert.deepEqual(
    inputs().map((c) => c.params["type"]),
    ["mousePressed", "mouseReleased"],
  );
});

async function logsOf(run: () => Promise<void>): Promise<string> {
  const logged: unknown[][] = [];
  const names = ["log", "info", "warn", "error", "debug", "trace"] as const;
  const originals = names.map((m) => console[m]);
  for (const m of names) {
    console[m] = (...args: unknown[]) => void logged.push(args);
  }
  try {
    await run();
  } finally {
    names.forEach((m, i) => {
      console[m] = originals[i] as (typeof console)[typeof m];
    });
  }
  return inspect(logged, { depth: 8 });
}

test("a CDP error in a click on a live tab is ACTION_FAILED, logged with the method, the code and the CDP error number and without the CDP message", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, CLICK_SAVE);
  fake.cdp.set("DOM.getNodeForLocation", () => {
    throw new Error('{"code":-32000,"message":"SENTINEL-997-cdp Save changes"}');
  });
  let answer: Record<string, unknown> = {};
  const logs = await logsOf(async () => {
    answer = await commit(desktop, report);
  });
  assert.deepEqual(answer, { result: null, error: "ACTION_FAILED" });
  assert.deepEqual(inputs(), []);
  assert.match(logs, /method=DOM\.getNodeForLocation code=ACTION_FAILED cdp=-32000/);
  assert.doesNotMatch(logs, /SENTINEL-997/);
  assert.doesNotMatch(JSON.stringify(desktop.received), /SENTINEL-997/);
});

test("a CDP error in a click on a tab that was closed meanwhile is TAB_UNAVAILABLE", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, CLICK_SAVE);
  fake.cdp.set("DOM.getNodeForLocation", () => {
    fake.closeTab(7);
    throw new Error("No tab with given id 7.");
  });
  assert.deepEqual(await commit(desktop, report), { result: null, error: "TAB_UNAVAILABLE" });
});

test("a CDP error in a click after Chrome detached the debugger from a live tab is DEBUGGER_DETACHED", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, CLICK_SAVE);
  fake.cdp.set("DOM.getNodeForLocation", async () => {
    await controller.debuggerDetached(7, "replaced_with_devtools");
    throw new Error("Debugger is not attached to the tab with id: 7.");
  });
  assert.deepEqual(await commit(desktop, report), { result: null, error: "DEBUGGER_DETACHED" });
});

test("a CDP error after the mouse button went down is INPUT_UNCONFIRMED", async () => {
  const desktop = await savePage();
  stage.onRelease = () => {
    throw new Error("Input.dispatchMouseEvent failed");
  };
  assert.deepEqual(await commit(desktop, await prepare(desktop, CLICK_SAVE)), { result: null, error: "INPUT_UNCONFIRMED" });
  assert.deepEqual(
    inputs().map((c) => c.params["type"]),
    ["mousePressed", "mouseReleased"],
  );
});

test("a CDP error while preparing an action on a live tab is ACTION_FAILED and keeps the page content out of the log", async () => {
  const desktop = await savePage();
  fake.cdp.set("Accessibility.getPartialAXTree", () => {
    throw new Error("SENTINEL-997-prepare");
  });
  let error: unknown = null;
  const logs = await logsOf(async () => {
    error = (await prepare(desktop, CLICK_SAVE)).error;
  });
  assert.equal(error, "ACTION_FAILED");
  assert.match(logs, /Accessibility\.getPartialAXTree/);
  assert.doesNotMatch(logs, /SENTINEL-997/);
});

test("a double right click presses and releases twice with rising click counts", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, { click: { element: "e1", button: "right", click_count: 2 } });
  assert.equal((await commit(desktop, report))["error"], null);
  assert.deepEqual(
    inputs().map((c) => [c.params["type"], c.params["button"], c.params["clickCount"]]),
    [
      ["mousePressed", "right", 1],
      ["mouseReleased", "right", 1],
      ["mousePressed", "right", 2],
      ["mouseReleased", "right", 2],
    ],
  );
});

test("a target that changes between the clicks of a double click is INPUT_UNCONFIRMED", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, { click: { element: "e1", button: "left", click_count: 2 } });
  let checks = 0;
  stage.hit = () => (++checks <= 2 ? 31 : 32);
  assert.deepEqual(await commit(desktop, report), { result: null, error: "INPUT_UNCONFIRMED" });
  assert.deepEqual(
    inputs().map((c) => [c.params["type"], c.params["clickCount"]]),
    [
      ["mousePressed", 1],
      ["mouseReleased", 1],
      ["mousePressed", 2],
    ],
  );
});

test("with show_actions off the action runs in the background with focus emulation and no outline", async () => {
  const desktop = await savePage({ showActions: false });
  const report = await prepare(desktop, CLICK_SAVE);
  const from = fake.cdpCalls.length;
  assert.equal((await commit(desktop, report))["error"], null);
  const emulation = fake.cdpCalls.slice(from).filter((c) => c.method === "Emulation.setFocusEmulationEnabled");
  assert.deepEqual(
    emulation.map((c) => c.params),
    [{ enabled: true }, { enabled: false }],
  );
  assert.ok(!methods(from).some((m) => m.startsWith("Overlay.") || m === "Page.bringToFront" || m === "DOM.enable"));
});

test("a label swapped in the same place between prepare and commit is TARGET_CHANGED and nothing is pressed", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, CLICK_SAVE);
  page(["BUTTON", { $id: 31 }, "Delete project"], ["BUTTON", { $id: 32 }, "Cancel"]);
  stage.ax[31] = { role: "button", name: "Delete project" };
  assert.deepEqual(await commit(desktop, report), { result: null, error: "TARGET_CHANGED" });
  assert.deepEqual(inputs(), []);
});

test("another element under the point before the press is TARGET_OBSCURED, after it INPUT_UNCONFIRMED, and stops the click", async () => {
  const desktop = await savePage();
  stage.hit = () => 32;
  assert.deepEqual(await commit(desktop, await prepare(desktop, CLICK_SAVE)), { result: null, error: "TARGET_OBSCURED" });
  assert.deepEqual(inputs(), []);
  let checks = 0;
  stage.hit = () => (++checks === 1 ? 31 : 32);
  assert.deepEqual(await commit(desktop, await prepare(desktop, CLICK_SAVE, "p2")), { result: null, error: "INPUT_UNCONFIRMED" });
  assert.deepEqual(
    inputs().map((c) => c.params["type"]),
    ["mousePressed"],
  );
});

test("another action on the tab drops the actions prepared there, and a level below act drops every one", async () => {
  const desktop = await savePage();
  const first = await prepare(desktop, CLICK_SAVE, "p1");
  const second = await prepare(desktop, { click: { element: "e2", button: "left", click_count: 1 } }, "p2");
  assert.equal((await commit(desktop, second))["error"], null);
  assert.deepEqual(await commit(desktop, first), { result: null, error: "NOT_PREPARED" });
  const third = await prepare(desktop, CLICK_SAVE, "p3");
  desktop.policy("s1", { level: "browse", sites: SITES });
  await waitFor(() => session()?.level === "browse");
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.deepEqual(await commit(desktop, third), { result: null, error: "NOT_PREPARED" });
  assert.deepEqual((await prepare(desktop, CLICK_SAVE, "p4")).error, "ACTION_BLOCKED_BY_POLICY");
});

test("an act session refuses to prepare before its first session.pages frame, and a stale or unknown reference is STALE_REF", async () => {
  const desktop = await actSession({ pages: false });
  assert.equal((await prepare(desktop, CLICK_SAVE)).error, "SESSION_BUSY");
  desktop.send("session.pages", { sensitive_pages: [], show_actions: true }, { session: "s1" });
  await waitFor(() => session()?.sensitivePages !== null);
  page(...SAVE_PAGE);
  assert.equal((await prepare(desktop, CLICK_SAVE, "p2")).error, "STALE_REF");
  await readPage(desktop);
  page(["BUTTON", { $id: 99 }, "Other"]);
  assert.equal((await prepare(desktop, CLICK_SAVE, "p3")).error, "STALE_REF");
});

test("a point, focus or chord action without a site that works from screenshots is ACTION_BLOCKED_BY_POLICY without touching the page", async () => {
  const desktop = await actSession();
  const from = fake.cdpCalls.length;
  for (const [id, action] of [
    ["p1", { click_point: { coordinate: [10, 10], click_count: 1, modifiers: [] } }],
    ["p2", { type_focus: { text: "Jan" } }],
    ["p3", { press_chord: { key: "Ctrl+B", repeat: 1 } }],
  ] as const) {
    assert.equal((await prepare(desktop, action, id)).error, "ACTION_BLOCKED_BY_POLICY");
  }
  assert.deepEqual(methods(from), []);
});

test("typing focuses the field, checks the focus and inserts the text; the agent never sees the field's value", async () => {
  const desktop = await actSession();
  page(["LABEL", { for: "c" }, "Comment"], ["TEXTAREA", { id: "c", $id: 40, $value: "earlier draft" }]);
  stage.ax = { 40: { role: "textbox", name: "Comment" } };
  assert.equal(await readPage(desktop), "Comment field [Comment](#e1)");
  const report = await prepare(desktop, { type: { element: "e1", text: "Gotowe, PR #12", replace: false } });
  assert.equal(report.report?.kind, "input");
  assert.equal((await commit(desktop, report))["error"], null);
  assert.deepEqual(
    inputs().map((c) => [c.method, c.params]),
    [["Input.insertText", { text: "Gotowe, PR #12" }]],
  );
  assert.ok(fake.cdpCalls.findIndex((c) => c.method === "DOM.focus") < fake.cdpCalls.findIndex((c) => c.method === "Input.insertText"));
  assert.doesNotMatch(JSON.stringify(desktop.received), /earlier draft|Gotowe/);
});

test("typing into an element that does not take inserted text sends keys, one checked key at a time, and refuses control characters", async () => {
  const desktop = await actSession();
  page(["DIV", { role: "gridcell", "aria-label": "C10", tabindex: "0", $id: 50 }, "12"]);
  stage.ax = { 50: { role: "gridcell", name: "C10", value: "12" } };
  assert.equal(await readPage(desktop), "[12](#e1)");
  assert.equal((await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "42", replace: false } })))["error"], null);
  assert.deepEqual(
    inputs().map((c) => [c.method, c.params["type"] ?? null, c.params["text"] ?? null]),
    [
      ["Input.insertText", null, "42"],
      ["Input.dispatchKeyEvent", "keyDown", "4"],
      ["Input.dispatchKeyEvent", "keyUp", null],
      ["Input.dispatchKeyEvent", "keyDown", "2"],
      ["Input.dispatchKeyEvent", "keyUp", null],
    ],
  );
  fake.cdpCalls.length = 0;
  assert.deepEqual(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "a\nb", replace: false } }, "p2")), {
    result: null,
    error: "NOT_ACTIONABLE",
  });
  assert.deepEqual(inputs(), []);
});

test("typing a line break into a native field inserts it", async () => {
  const desktop = await actSession();
  page(["LABEL", { for: "c" }, "Comment"], ["TEXTAREA", { id: "c", $id: 40 }]);
  stage.ax = { 40: { role: "textbox", name: "Comment" } };
  await readPage(desktop);
  assert.equal((await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "a\nb", replace: false } })))["error"], null);
  assert.deepEqual(
    inputs().map((c) => [c.method, c.params]),
    [["Input.insertText", { text: "a\nb" }]],
  );
});

async function labelPage(...body: DomNode[]): Promise<{ desktop: FakeDesktop; ref: string }> {
  const desktop = await actSession();
  page(...body);
  stage.ax = { 42: { role: "checkbox", name: "EU 42" } };
  const text = await readPage(desktop);
  const ref = /field \[EU 42[^\]]*\]\(#(e\d+)\)/.exec(text)?.[1];
  assert.ok(ref !== undefined, text);
  return { desktop, ref };
}

function clickOn(ref: string): Record<string, unknown> {
  return { click: { element: ref, button: "left", click_count: 1 } };
}

test("a click on a hidden checkbox lands on its styled label named by for and counts as a hit on the checkbox", async () => {
  const { desktop, ref } = await labelPage(
    ["LABEL", { for: "size-42", $id: 40 }, ["SPAN", { $id: 41 }, "EU 42"]],
    ["INPUT", { type: "checkbox", id: "size-42", $id: 42 }],
  );
  stage.hit = () => 41;
  assert.equal((await commit(desktop, await prepare(desktop, clickOn(ref))))["error"], null);
  assert.deepEqual(
    inputs().map((c) => c.params["type"]),
    ["mousePressed", "mouseReleased"],
  );
});

test("a click that lands on the label around the checkbox counts as a hit on the checkbox", async () => {
  const { desktop, ref } = await labelPage([
    "LABEL",
    { $id: 40 },
    ["INPUT", { type: "checkbox", $id: 42 }],
    ["SPAN", { $id: 41 }, "EU 42"],
  ]);
  stage.hit = () => 40;
  assert.equal((await commit(desktop, await prepare(desktop, clickOn(ref))))["error"], null);
});

test("a link inside the label, a label of another field and a label naming another field by for are not hits on the checkbox", async () => {
  const { desktop, ref } = await labelPage(
    ["LABEL", { for: "size-42", $id: 40 }, "EU 42 ", ["A", { href: "/size-guide", $id: 43 }, "size guide"]],
    ["LABEL", { for: "size-43", $id: 46 }, ["INPUT", { type: "checkbox", id: "size-42", $id: 42 }], "wrapped"],
    ["LABEL", { for: "size-43", $id: 44 }, "EU 43"],
    ["INPUT", { type: "checkbox", id: "size-43", $id: 45 }],
  );
  for (const [i, hit] of [43, 44, 46].entries()) {
    stage.hit = () => hit;
    assert.deepEqual(await commit(desktop, await prepare(desktop, clickOn(ref), `p${i}`)), { result: null, error: "TARGET_OBSCURED" }, `node ${hit}`);
  }
  assert.deepEqual(inputs(), []);
});

test("a label whose for names an earlier element with the same id is not a hit on the checkbox", async () => {
  const { desktop, ref } = await labelPage(
    ["INPUT", { type: "checkbox", id: "size-42", "aria-label": "Gift wrap", $id: 45 }],
    ["LABEL", { for: "size-42", $id: 40 }, ["SPAN", { $id: 41 }, "EU 42"]],
    ["INPUT", { type: "checkbox", id: "size-42", $id: 42 }],
  );
  stage.hit = () => 41;
  assert.deepEqual(await commit(desktop, await prepare(desktop, clickOn(ref))), { result: null, error: "TARGET_OBSCURED" });
  assert.deepEqual(inputs(), []);
});

test("a label whose for names an id that an earlier shadow root also uses is a hit on the checkbox in its own tree", async () => {
  const { desktop, ref } = await labelPage(
    ["DIV", {}, ["SPAN", { $shadow: true }, ["INPUT", { type: "checkbox", id: "size-42", "aria-label": "Gift wrap", $id: 45 }]]],
    ["LABEL", { for: "size-42", $id: 40 }, ["SPAN", { $id: 41 }, "EU 42"]],
    ["INPUT", { type: "checkbox", id: "size-42", $id: 42 }],
  );
  stage.hit = () => 41;
  assert.equal((await commit(desktop, await prepare(desktop, clickOn(ref))))["error"], null);
});

test("a label around a shadow host with a field inside is a hit on the field of its own tree", async () => {
  const { desktop, ref } = await labelPage([
    "LABEL",
    { $id: 40 },
    ["DIV", {}, ["SPAN", { $shadow: true }, ["INPUT", { type: "checkbox", "aria-label": "Gift wrap", $id: 45 }]]],
    ["INPUT", { type: "checkbox", $id: 42 }],
    ["SPAN", { $id: 41 }, "EU 42"],
  ]);
  stage.hit = () => 41;
  assert.equal((await commit(desktop, await prepare(desktop, clickOn(ref))))["error"], null);
});

test("a label around two fields is not a hit on the second one", async () => {
  const { desktop, ref } = await labelPage([
    "LABEL",
    { $id: 46 },
    ["INPUT", { type: "checkbox", "aria-label": "Gift wrap", $id: 47 }],
    ["INPUT", { type: "checkbox", $id: 42 }],
    ["SPAN", { $id: 48 }, "EU 42"],
  ]);
  stage.hit = () => 48;
  assert.deepEqual(await commit(desktop, await prepare(desktop, clickOn(ref))), { result: null, error: "TARGET_OBSCURED" });
  assert.deepEqual(inputs(), []);
});

function keyEvents(): unknown[][] {
  return inputs()
    .filter((c) => c.method.startsWith("Input."))
    .map((c) => [c.method, c.params["type"] ?? null, c.params["text"] ?? null]);
}

async function gridcell(desktop: FakeDesktop, value: string | undefined): Promise<void> {
  page(["DIV", { role: "gridcell", "aria-label": "C10", tabindex: "0", $id: 50 }, "12"]);
  stage.ax = { 50: { role: "gridcell", name: "C10", ...(value === undefined ? {} : { value }) } };
  assert.equal(await readPage(desktop), "[12](#e1)");
}

function pageTextAfterInsert(content: { before: string; after: string }): void {
  let inserted = false;
  fake.cdp.set("Input.insertText", () => {
    inserted = true;
    return {};
  });
  fake.cdp.set("Page.createIsolatedWorld", () => ({ executionContextId: 9 }));
  fake.cdp.set("DOM.resolveNode", () => ({ object: { type: "object", objectId: "obj-2" } }));
  fake.cdp.set("Runtime.callFunctionOn", (call) => {
    const declared = new Function(`return ${String(call.params["functionDeclaration"])}`)() as (...args: unknown[]) => unknown;
    const args = (call.params["arguments"] as { value: unknown }[]).map((a) => a.value);
    return { result: { value: declared.apply({ textContent: inserted ? content.after : content.before }, args) } };
  });
}

test("typing into an element whose accessibility value changed after the insert sends no keys", async () => {
  const desktop = await actSession();
  await gridcell(desktop, "12");
  fake.cdp.set("Input.insertText", () => {
    stage.ax[50] = { role: "gridcell", name: "C10", value: "1242" };
    return {};
  });
  assert.equal((await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "42", replace: false } })))["error"], null);
  assert.deepEqual(keyEvents(), [["Input.insertText", null, "42"]]);
  assert.ok(!fake.cdpCalls.some((c) => c.method === "Runtime.callFunctionOn"));
});

test("typing into an element without an accessibility value checks its text in the isolated world and sends no keys when the text changed", async () => {
  const desktop = await actSession();
  await gridcell(desktop, undefined);
  pageTextAfterInsert({ before: "12", after: "1242" });
  assert.equal((await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "42", replace: false } })))["error"], null);
  assert.deepEqual(keyEvents(), [["Input.insertText", null, "42"]]);
  const calls = fake.cdpCalls.filter((c) => c.method === "Runtime.callFunctionOn");
  assert.equal(calls.length, 2);
  for (const call of calls) {
    assert.deepEqual(call.params, {
      objectId: "obj-2",
      functionDeclaration: TEXT_FINGERPRINT,
      arguments: [],
      returnByValue: true,
    });
  }
  assert.doesNotMatch(JSON.stringify(desktop.received), /"42"/);
});

test("typing into an element without an accessibility value sends keys when its text did not change", async () => {
  const desktop = await actSession();
  await gridcell(desktop, undefined);
  pageTextAfterInsert({ before: "12", after: "12" });
  assert.equal((await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "42", replace: false } })))["error"], null);
  assert.deepEqual(keyEvents(), [
    ["Input.insertText", null, "42"],
    ["Input.dispatchKeyEvent", "keyDown", "4"],
    ["Input.dispatchKeyEvent", "keyUp", null],
    ["Input.dispatchKeyEvent", "keyDown", "2"],
    ["Input.dispatchKeyEvent", "keyUp", null],
  ]);
});

test("typing into an element without an accessibility value sends no keys when the editor replaced the spaces of the inserted text", async () => {
  const desktop = await actSession();
  await gridcell(desktop, undefined);
  pageTextAfterInsert({ before: "Notes:", after: "Notes:see\u00a0PR\u00a012" });
  assert.equal((await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "see PR 12", replace: false } })))["error"], null);
  assert.deepEqual(keyEvents(), [["Input.insertText", null, "see PR 12"]]);
});

test("typing into an element without an accessibility value sends no keys when the insert overlaps an earlier occurrence of the text", async () => {
  const desktop = await actSession();
  await gridcell(desktop, undefined);
  pageTextAfterInsert({ before: "abc", after: "aabcbc" });
  assert.equal((await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "abc", replace: false } })))["error"], null);
  assert.deepEqual(keyEvents(), [["Input.insertText", null, "abc"]]);
});

test("typing is refused before any input when neither the accessibility value nor the page text can be read", async () => {
  const desktop = await actSession();
  await gridcell(desktop, undefined);
  assert.deepEqual(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "42", replace: false } })), {
    result: null,
    error: "NOT_ACTIONABLE",
  });
  assert.deepEqual(keyEvents(), []);
});

test("typing is INPUT_UNCONFIRMED without keys when the accessibility value is gone after the insert", async () => {
  const desktop = await actSession();
  await gridcell(desktop, "12");
  fake.cdp.set("Input.insertText", () => {
    stage.ax[50] = { role: "gridcell", name: "C10" };
    return {};
  });
  assert.deepEqual(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "42", replace: false } })), {
    result: null,
    error: "INPUT_UNCONFIRMED",
  });
  assert.deepEqual(keyEvents(), [["Input.insertText", null, "42"]]);
});

test("typing into a field whose insert fails after it was sent is INPUT_UNCONFIRMED", async () => {
  const desktop = await actSession();
  page(["LABEL", { for: "c" }, "Comment"], ["TEXTAREA", { id: "c", $id: 40 }]);
  stage.ax = { 40: { role: "textbox", name: "Comment" } };
  await readPage(desktop);
  fake.cdp.set("Input.insertText", () => {
    throw new Error("Input.insertText failed");
  });
  assert.deepEqual(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "x", replace: false } })), {
    result: null,
    error: "INPUT_UNCONFIRMED",
  });
});

async function commentField(desktop: FakeDesktop): Promise<void> {
  page(["LABEL", { for: "c" }, "Comment"], ["TEXTAREA", { id: "c", $id: 40 }]);
  stage.ax = { 40: { role: "textbox", name: "Comment" } };
  await readPage(desktop);
}

test("typing that another extension pauses after the text was sent is INPUT_UNCONFIRMED", async () => {
  const desktop = await actSession();
  await commentField(desktop);
  fake.cdp.set("Input.insertText", () => {
    void controller.debuggerDetached(7, "target_closed");
    throw new Error("Detached while handling command.");
  });
  assert.deepEqual(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "x", replace: false } })), {
    result: null,
    error: "INPUT_UNCONFIRMED",
  });
});

test("typing that the person stops after the text was sent is INPUT_UNCONFIRMED", async () => {
  const desktop = await actSession();
  await commentField(desktop);
  fake.cdp.set("Input.insertText", () => {
    void controller.handlePanelRequest({ cmd: "stop" });
    throw new Error("Detached while handling command.");
  });
  assert.deepEqual(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "x", replace: false } })), {
    result: null,
    error: "INPUT_UNCONFIRMED",
  });
  assert.equal(session()?.halted, true);
});

test("typing that another extension pauses before any input keeps the pause's code", async () => {
  const desktop = await actSession();
  await commentField(desktop);
  fake.cdp.set("DOM.focus", () => {
    void controller.debuggerDetached(7, "target_closed");
    throw new Error("Detached while handling command.");
  });
  assert.deepEqual(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "x", replace: false } })), {
    result: null,
    error: "BLOCKED_BY_OTHER_EXTENSION",
  });
  assert.deepEqual(inputs(), []);
});

test("typing whose text went through before another extension paused the tab is INPUT_UNCONFIRMED", async () => {
  const desktop = await actSession();
  await commentField(desktop);
  fake.cdp.set("Input.insertText", async () => {
    await controller.debuggerDetached(7, "target_closed");
    return {};
  });
  assert.deepEqual(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "x", replace: false } })), {
    result: null,
    error: "INPUT_UNCONFIRMED",
  });
});

test("a key press after which the tab is no longer a web page is INPUT_UNCONFIRMED", async () => {
  const desktop = await actSession();
  page(["INPUT", { type: "text", "aria-label": "Note", $id: 60 }]);
  stage.ax = { 60: { role: "textbox", name: "Note" } };
  stage.focused = 60;
  fake.cdp.set("Input.dispatchKeyEvent", (call) => {
    if (call.params["type"] === "keyUp") {
      fake.cdp.set("Target.getTargetInfo", () => ({ targetInfo: { url: "chrome://newtab/", title: "New Tab" } }));
    }
    return {};
  });
  assert.deepEqual(await commit(desktop, await prepare(desktop, { press_key: { key: "ArrowDown", element: null } })), {
    result: null,
    error: "INPUT_UNCONFIRMED",
  });
});

test("typing by keys that loses the focus after the first key is INPUT_UNCONFIRMED", async () => {
  const desktop = await actSession();
  await gridcell(desktop, "12");
  fake.cdp.set("Input.dispatchKeyEvent", (call) => {
    if (call.params["type"] === "keyUp") {
      stage.focused = null;
    }
    return {};
  });
  assert.deepEqual(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "42", replace: false } })), {
    result: null,
    error: "INPUT_UNCONFIRMED",
  });
  assert.deepEqual(keyEvents(), [
    ["Input.insertText", null, "42"],
    ["Input.dispatchKeyEvent", "keyDown", "4"],
    ["Input.dispatchKeyEvent", "keyUp", null],
  ]);
});

test("typing is refused when the field does not take the focus", async () => {
  const desktop = await actSession();
  page(["INPUT", { type: "text", "aria-label": "Title", $id: 41 }]);
  stage.ax = { 41: { role: "textbox", name: "Title" } };
  await readPage(desktop);
  fake.cdp.set("DOM.focus", () => ({}));
  assert.deepEqual(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "x", replace: false } })), {
    result: null,
    error: "NOT_ACTIONABLE",
  });
  assert.deepEqual(inputs(), []);
});

test("a field that was a password field is a user step after it turned into a text field, and its commit sends nothing", async () => {
  const desktop = await actSession();
  page(["INPUT", { type: "password", "aria-label": "Password", $id: 43 }], ["BUTTON", { $id: 44 }, "Show password"]);
  stage.ax = { 43: { role: "textbox", name: "Password" } };
  await readPage(desktop);
  page(["INPUT", { type: "text", "aria-label": "Password", $id: 43, $value: "hunter2" }]);
  const report = await prepare(desktop, { type: { element: "e1", text: "x", replace: false } });
  assert.equal(report.report?.user_step, "password");
  assert.deepEqual(await commit(desktop, report), { result: null, error: "USER_STEP" });
  assert.deepEqual(inputs(), []);
  assert.doesNotMatch(JSON.stringify(desktop.received), /hunter2/);
});

function resultOf(answer: Record<string, unknown>): Record<string, unknown> {
  assert.equal(answer["error"], null);
  return answer["result"] as Record<string, unknown>;
}

test("pressKey with a ref focuses the field, checks it holds the only focus, presses the key there and names it in the result", async () => {
  const desktop = await actSession();
  await commentField(desktop);
  const report = await prepare(desktop, { press_key: { key: "Backspace", element: "e1" } });
  assert.equal(report.error, null);
  assert.equal(report.report?.kind, "input");
  assert.deepEqual(resultOf(await commit(desktop, report))["target"], { role: "textbox", name: "Comment" });
  const focus = fake.cdpCalls.findIndex((c) => c.method === "DOM.focus" && c.params["backendNodeId"] === 40);
  assert.ok(focus >= 0 && focus < fake.cdpCalls.findIndex((c) => c.method === "Input.dispatchKeyEvent"));
  assert.deepEqual(
    inputs().map((c) => c.params),
    [
      { type: "rawKeyDown", key: "Backspace", code: "Backspace", windowsVirtualKeyCode: 8 },
      { type: "keyUp", key: "Backspace", code: "Backspace", windowsVirtualKeyCode: 8 },
    ],
  );
});

const KEY_SENTINEL = "SENTINEL-7f3a";

async function keyTargetOf(field: unknown[]): Promise<void> {
  const desktop = await actSession();
  page(field);
  stage.ax = { 40: { role: "textbox", name: "" } };
  await readPage(desktop);
  const answer = await commit(desktop, await prepare(desktop, { press_key: { key: "End", element: "e1" } }));
  assert.deepEqual(resultOf(answer)["target"], { role: "textbox", name: "" });
  assert.doesNotMatch(JSON.stringify(answer), new RegExp(KEY_SENTINEL));
}

test("pressKey names a textarea by its accessible name only, never by the text it holds", async () => {
  await keyTargetOf(["TEXTAREA", { $id: 40 }, KEY_SENTINEL]);
});

test("pressKey names an editing host by its accessible name only, never by the text it holds", async () => {
  await keyTargetOf(["DIV", { contenteditable: "true", $id: 40 }, KEY_SENTINEL]);
});

test("pressKey names a node inside an editing host by its accessible name only, never by the text it holds", async () => {
  await keyTargetOf(["DIV", { contenteditable: "true", $id: 41 }, ["P", { role: "textbox", $id: 40 }, KEY_SENTINEL]]);
});

test("pressKey with a ref on a field that does not take the focus sends no key", async () => {
  const desktop = await actSession();
  await commentField(desktop);
  fake.cdp.set("DOM.focus", () => ({}));
  const report = await prepare(desktop, { press_key: { key: "Delete", element: "e1" } });
  assert.deepEqual(await commit(desktop, report), { result: null, error: "NOT_ACTIONABLE" });
  assert.deepEqual(inputs(), []);
});

test("pressKey with a ref classifies the element it names, so Enter in a password field stays a user step", async () => {
  const desktop = await actSession();
  page(["FORM", { action: "/login", method: "post" }, ["INPUT", { type: "password", "aria-label": "Password", $id: 61 }]]);
  stage.ax = { 61: { role: "textbox", name: "Password" } };
  await readPage(desktop);
  const report = await prepare(desktop, { press_key: { key: "Enter", element: "e1" } });
  assert.equal(report.report?.user_step, "password");
});

test("pressKey without a ref names the focused element in the result, and null when the key went to the page", async () => {
  const desktop = await savePage();
  stage.focused = 31;
  assert.deepEqual(resultOf(await commit(desktop, await prepare(desktop, { press_key: { key: "Enter", element: null } })))["target"], {
    role: "button",
    name: "Save changes",
  });
  stage.focused = null;
  assert.equal(resultOf(await commit(desktop, await prepare(desktop, { press_key: { key: "ArrowDown", element: null } }, "p2")))["target"], null);
});

test("pressKey without a ref looks for the focus with focus emulation on, when preparing and when committing with the tab in front", async () => {
  const desktop = await savePage();
  stage.focused = 31;
  const from = fake.cdpCalls.length;
  const report = await prepare(desktop, { press_key: { key: "ArrowDown", element: null } });
  const preparing = fake.cdpCalls.slice(from).map((c) => (c.method === "Emulation.setFocusEmulationEnabled" ? `emulation ${String(c.params["enabled"])}` : c.method));
  const on = preparing.indexOf("emulation true");
  assert.ok(on >= 0 && on < preparing.indexOf("Accessibility.getFullAXTree"), preparing.join());
  assert.ok(preparing.lastIndexOf("Accessibility.getFullAXTree") < preparing.indexOf("emulation false"), preparing.join());
  const committing = fake.cdpCalls.length;
  assert.equal((await commit(desktop, report))["error"], null);
  const emulation = fake.cdpCalls.slice(committing).filter((c) => c.method === "Emulation.setFocusEmulationEnabled");
  assert.deepEqual(
    emulation.map((c) => c.params),
    [{ enabled: true }, { enabled: false }],
  );
});

function isolatedWorld(): void {
  fake.cdp.set("Page.createIsolatedWorld", () => ({ executionContextId: 9 }));
  fake.cdp.set("DOM.resolveNode", () => ({ object: { type: "object", objectId: "obj-2" } }));
  fake.cdp.set("Runtime.callFunctionOn", () => ({ result: { type: "undefined" } }));
}

test("type with replace selects the field's contents in the isolated world, then inserts, and reports the lengths before and after", async () => {
  const desktop = await actSession();
  isolatedWorld();
  page(["LABEL", { for: "c" }, "Comment"], ["TEXTAREA", { id: "c", $id: 40 }]);
  stage.ax = { 40: { role: "textbox", name: "Comment", value: "testtest" } };
  await readPage(desktop);
  fake.cdp.set("Input.insertText", (call) => {
    stage.ax[40] = { role: "textbox", name: "Comment", value: String(call.params["text"]) };
    return {};
  });
  const report = await prepare(desktop, { type: { element: "e1", text: "zażółć", replace: true } });
  assert.equal(report.report?.kind, "input");
  const result = resultOf(await commit(desktop, report));
  assert.deepEqual([result["length_before"], result["length_after"]], [8, 6]);
  const select = fake.cdpCalls.findIndex((c) => c.method === "Runtime.callFunctionOn");
  assert.deepEqual(fake.cdpCalls[select]?.params["functionDeclaration"], SELECT_CONTENTS);
  assert.deepEqual(fake.cdpCalls[select]?.params["arguments"], []);
  assert.ok(fake.cdpCalls.findIndex((c) => c.method === "DOM.focus") < select);
  assert.ok(select < fake.cdpCalls.findIndex((c) => c.method === "Input.insertText"));
  assert.deepEqual(keyEvents(), [["Input.insertText", null, "zażółć"]]);
  assert.doesNotMatch(JSON.stringify(desktop.received), /testtest|zażółć/);
});

test("type with replace and an empty text clears the field with Delete", async () => {
  const desktop = await actSession();
  isolatedWorld();
  page(["LABEL", { for: "c" }, "Comment"], ["TEXTAREA", { id: "c", $id: 40 }]);
  stage.ax = { 40: { role: "textbox", name: "Comment", value: "test" } };
  await readPage(desktop);
  assert.equal((await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "", replace: true } })))["error"], null);
  assert.equal(fake.cdpCalls.filter((c) => c.method === "Runtime.callFunctionOn").length, 1);
  assert.deepEqual(
    inputs()
      .filter((c) => c.method.startsWith("Input."))
      .map((c) => c.params),
    [
      { type: "rawKeyDown", key: "Delete", code: "Delete", windowsVirtualKeyCode: 46 },
      { type: "keyUp", key: "Delete", code: "Delete", windowsVirtualKeyCode: 46 },
    ],
  );
});

function worldNode(self: object): void {
  fake.cdp.set("Page.createIsolatedWorld", () => ({ executionContextId: 9 }));
  fake.cdp.set("DOM.resolveNode", () => ({ object: { type: "object", objectId: "obj-2" } }));
  fake.cdp.set("Runtime.callFunctionOn", (call) => {
    const declared = new Function("HTMLInputElement", "HTMLTextAreaElement", `return ${String(call.params["functionDeclaration"])}`)(
      class {},
      class {},
    ) as (this: object) => unknown;
    try {
      return { result: { type: "undefined", value: declared.call(self) } };
    } catch {
      return { result: { type: "object", subtype: "error" }, exceptionDetails: { exceptionId: 1, text: "Uncaught", lineNumber: 0, columnNumber: 0 } };
    }
  });
}

function editingNode(parent: object | null): { parentElement: object | null; isContentEditable: true; ownerDocument: object; selected: unknown[] } {
  const selected: unknown[] = [];
  const ownerDocument = {
    createRange: () => ({ selectNodeContents: (node: unknown) => selected.push(node) }),
    getSelection: () => ({ removeAllRanges: () => undefined, addRange: () => undefined }),
  };
  return { parentElement: parent, isContentEditable: true, ownerDocument, selected };
}

test("type with replace and an empty text on an editing host whose text Delete leaves unchanged does not end as a success", async () => {
  const desktop = await actSession();
  await gridcell(desktop, "12");
  worldNode(editingNode({ isContentEditable: false }));
  assert.deepEqual(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "", replace: true } })), {
    result: null,
    error: "INPUT_UNCONFIRMED",
  });
  assert.deepEqual(keyEvents(), [
    ["Input.dispatchKeyEvent", "rawKeyDown", null],
    ["Input.dispatchKeyEvent", "keyUp", null],
  ]);
});

test("type with replace and an empty text on an editing host that is already empty is a success", async () => {
  const desktop = await actSession();
  await gridcell(desktop, "");
  worldNode(editingNode({ isContentEditable: false }));
  const result = resultOf(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "", replace: true } })));
  assert.deepEqual([result["length_before"], result["length_after"]], [0, 0]);
});

test("type with replace and an empty text on an editing host that Delete empties is a success", async () => {
  const desktop = await actSession();
  await gridcell(desktop, "12");
  worldNode(editingNode({ isContentEditable: false }));
  fake.cdp.set("Input.dispatchKeyEvent", () => {
    stage.ax[50] = { role: "gridcell", name: "C10", value: "" };
    return {};
  });
  const result = resultOf(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "", replace: true } })));
  assert.deepEqual([result["length_before"], result["length_after"]], [2, 0]);
});

test("an editing host that Delete leaves with only the line break of its filler br reports length 0 after clearing", async () => {
  const desktop = await actSession();
  await gridcell(desktop, "12");
  worldNode(editingNode({ isContentEditable: false }));
  fake.cdp.set("Input.dispatchKeyEvent", () => {
    stage.ax[50] = { role: "gridcell", name: "C10", value: "\n" };
    return {};
  });
  const result = resultOf(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "", replace: true } })));
  assert.deepEqual([result["length_before"], result["length_after"]], [2, 0]);
});

test("clearing an editing host that holds only the line break of its filler br is a success with length 0", async () => {
  const desktop = await actSession();
  await gridcell(desktop, "\n");
  worldNode(editingNode({ isContentEditable: false }));
  const result = resultOf(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "", replace: true } })));
  assert.deepEqual([result["length_before"], result["length_after"]], [0, 0]);
});

test("an editing host with text keeps its line breaks in the length", async () => {
  const desktop = await actSession();
  await gridcell(desktop, "12\n");
  worldNode(editingNode({ isContentEditable: false }));
  fake.cdp.set("Input.insertText", () => {
    stage.ax[50] = { role: "gridcell", name: "C10", value: "7\n" };
    return {};
  });
  const result = resultOf(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "7", replace: true } })));
  assert.deepEqual([result["length_before"], result["length_after"]], [3, 2]);
});

test("a textarea that holds only a line break keeps length 1", async () => {
  const desktop = await actSession();
  isolatedWorld();
  page(["LABEL", { for: "c" }, "Comment"], ["TEXTAREA", { id: "c", $id: 40 }]);
  stage.ax = { 40: { role: "textbox", name: "Comment", value: "\n" } };
  await readPage(desktop);
  const result = resultOf(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "x", replace: false } })));
  assert.equal(result["length_before"], 1);
});

test("type with replace on an input selects its value and leaves exactly the new text", async () => {
  const desktop = await actSession();
  isolatedWorld();
  page(["LABEL", { for: "n" }, "Name"], ["INPUT", { id: "n", type: "text", $id: 41 }]);
  stage.ax = { 41: { role: "textbox", name: "Name", value: "Old name" } };
  await readPage(desktop);
  fake.cdp.set("Input.insertText", (call) => {
    stage.ax[41] = { role: "textbox", name: "Name", value: String(call.params["text"]) };
    return {};
  });
  const result = resultOf(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "Zoë \u{1F600}", replace: true } })));
  assert.deepEqual([result["length_before"], result["length_after"]], [8, 5]);
  assert.deepEqual(fake.cdpCalls.find((c) => c.method === "Runtime.callFunctionOn")?.params["functionDeclaration"], SELECT_CONTENTS);
  assert.deepEqual(keyEvents(), [["Input.insertText", null, "Zoë \u{1F600}"]]);
});

test("type with replace on a field that is empty before the action leaves exactly the new text", async () => {
  const desktop = await actSession();
  isolatedWorld();
  page(["LABEL", { for: "n" }, "Name"], ["INPUT", { id: "n", type: "text", $id: 41 }]);
  stage.ax = { 41: { role: "textbox", name: "Name", value: "" } };
  await readPage(desktop);
  fake.cdp.set("Input.insertText", (call) => {
    stage.ax[41] = { role: "textbox", name: "Name", value: String(call.params["text"]) };
    return {};
  });
  const result = resultOf(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "42", replace: true } })));
  assert.deepEqual([result["length_before"], result["length_after"]], [0, 2]);
  assert.deepEqual(keyEvents(), [["Input.insertText", null, "42"]]);
});

test("type with replace into an editing host that already holds the text sends no keys after the insert", async () => {
  const desktop = await actSession();
  await gridcell(desktop, "42");
  worldNode(editingNode({ isContentEditable: false }));
  assert.equal((await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "42", replace: true } })))["error"], null);
  assert.deepEqual(keyEvents(), [["Input.insertText", null, "42"]]);
});

test("type with replace on a node inside a larger editing host is NOT_ACTIONABLE and types nothing", async () => {
  const desktop = await actSession();
  await gridcell(desktop, "12");
  const paragraph = editingNode(editingNode(null));
  worldNode(paragraph);
  assert.deepEqual(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "42", replace: true } })), {
    result: null,
    error: "NOT_ACTIONABLE",
  });
  assert.deepEqual(paragraph.selected, []);
  assert.deepEqual(keyEvents(), []);
});

test("type with replace on an element that is neither a native field nor an editing host is NOT_ACTIONABLE and types nothing", async () => {
  const desktop = await actSession();
  await gridcell(desktop, "12");
  worldNode({ parentElement: null, isContentEditable: false });
  assert.deepEqual(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "42", replace: true } })), {
    result: null,
    error: "NOT_ACTIONABLE",
  });
  assert.deepEqual(keyEvents(), []);
});

test("type with replace on an editing host selects the host's own contents, then inserts", async () => {
  const desktop = await actSession();
  await gridcell(desktop, "12");
  const host = editingNode({ isContentEditable: false });
  worldNode(host);
  fake.cdp.set("Input.insertText", () => {
    stage.ax[50] = { role: "gridcell", name: "C10", value: "42" };
    return {};
  });
  assert.equal((await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "42", replace: true } })))["error"], null);
  assert.deepEqual(host.selected, [host]);
  assert.deepEqual(keyEvents(), [["Input.insertText", null, "42"]]);
});

test("an empty input or textarea, which the accessibility tree gives without a value, reports length 0", async () => {
  const desktop = await actSession();
  for (const [tag, id] of [
    ["INPUT", "p1"],
    ["TEXTAREA", "p2"],
  ] as const) {
    page(["LABEL", { for: "c" }, "Comment"], [tag, { id: "c", $id: 40 }]);
    stage.ax = { 40: { role: "textbox", name: "Comment" } };
    await readPage(desktop);
    fake.cdp.set("Input.insertText", (call) => {
      stage.ax[40] = { role: "textbox", name: "Comment", value: String(call.params["text"]) };
      return {};
    });
    const result = resultOf(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "ab", replace: false } }, id)));
    assert.deepEqual([result["length_before"], result["length_after"]], [0, 2], tag);
  }
});

test("type into an input that holds no text, such as a checkbox, reports no lengths", async () => {
  const desktop = await actSession();
  page(["LABEL", { for: "c" }, "Agree"], ["INPUT", { id: "c", type: "checkbox", $id: 40 }]);
  stage.ax = { 40: { role: "checkbox", name: "Agree" } };
  await readPage(desktop);
  const result = resultOf(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "x", replace: false } })));
  assert.deepEqual([result["length_before"], result["length_after"]], [null, null]);
});

test("type with replace and an empty text on a textarea reports length 0 after it, though the accessibility tree drops the empty value", async () => {
  const desktop = await actSession();
  isolatedWorld();
  page(["LABEL", { for: "c" }, "Comment"], ["TEXTAREA", { id: "c", $id: 40 }]);
  stage.ax = { 40: { role: "textbox", name: "Comment", value: "test" } };
  await readPage(desktop);
  fake.cdp.set("Input.dispatchKeyEvent", () => {
    stage.ax[40] = { role: "textbox", name: "Comment" };
    return {};
  });
  const result = resultOf(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "", replace: true } })));
  assert.deepEqual([result["length_before"], result["length_after"]], [4, 0]);
});

test("typing into an editing host without an accessibility value reports no lengths", async () => {
  const desktop = await actSession();
  await gridcell(desktop, undefined);
  pageTextAfterInsert({ before: "12", after: "1242" });
  const result = resultOf(await commit(desktop, await prepare(desktop, { type: { element: "e1", text: "42", replace: false } })));
  assert.deepEqual([result["length_before"], result["length_after"]], [null, null]);
});

test("pressKey classifies Enter by the focused field and sends Enter with its text, other keys as raw keys", async () => {
  const desktop = await actSession();
  page(["FORM", { action: "/search", method: "post" }, ["INPUT", { type: "text", name: "q", "aria-label": "Note", $id: 60 }]]);
  stage.ax = { 60: { role: "textbox", name: "Note" } };
  stage.focused = 60;
  const enter = await prepare(desktop, { press_key: { key: "Enter", element: null } });
  assert.equal(enter.report?.kind, "submit");
  assert.equal(enter.report?.destination_origin, "https://example.com");
  assert.equal((await commit(desktop, enter))["error"], null);
  const arrow = await prepare(desktop, { press_key: { key: "ArrowDown", element: null } }, "p2");
  assert.equal(arrow.report?.kind, "interact");
  assert.equal((await commit(desktop, arrow))["error"], null);
  assert.deepEqual(
    inputs().map((c) => c.params),
    [
      { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r", unmodifiedText: "\r" },
      { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 },
      { type: "rawKeyDown", key: "ArrowDown", code: "ArrowDown", windowsVirtualKeyCode: 40 },
      { type: "keyUp", key: "ArrowDown", code: "ArrowDown", windowsVirtualKeyCode: 40 },
    ],
  );
});

test("a key press that fails after the key went down is INPUT_UNCONFIRMED", async () => {
  const desktop = await actSession();
  page(["INPUT", { type: "text", "aria-label": "Note", $id: 60 }]);
  stage.ax = { 60: { role: "textbox", name: "Note" } };
  stage.focused = 60;
  fake.cdp.set("Input.dispatchKeyEvent", (call) => {
    if (call.params["type"] === "keyUp") {
      throw new Error("Input.dispatchKeyEvent failed");
    }
    return {};
  });
  assert.deepEqual(await commit(desktop, await prepare(desktop, { press_key: { key: "ArrowDown", element: null } })), {
    result: null,
    error: "INPUT_UNCONFIRMED",
  });
});

test("select that typed the option label and then cannot choose it is INPUT_UNCONFIRMED", async () => {
  const desktop = await actSession();
  page([
    "SELECT",
    { "aria-label": "Status", $id: 22 },
    ["OPTION", { value: "open", $selected: true }, "Open"],
    ["OPTION", { value: "review", $selected: false }, "Code Review"],
  ]);
  await readPage(desktop);
  fake.cdp.set("Page.createIsolatedWorld", () => ({ executionContextId: 9 }));
  fake.cdp.set("DOM.resolveNode", () => ({ object: { type: "object", objectId: "obj-1" } }));
  fake.cdp.set("Runtime.callFunctionOn", () => ({ result: { type: "boolean", value: false } }));
  assert.deepEqual(await commit(desktop, await prepare(desktop, { select: { element: "e1", values: ["Code Review"] } })), {
    result: null,
    error: "INPUT_UNCONFIRMED",
  });
  assert.ok(inputs().some((c) => c.method === "Input.dispatchKeyEvent"));
});

test("select types the option label first and falls back to the extension's function in an isolated world", async () => {
  const desktop = await actSession();
  const select = (selected: boolean): DomNode => [
    "SELECT",
    { "aria-label": "Status", $id: 22 },
    ["OPTION", { value: "open", $selected: !selected }, "Open"],
    ["OPTION", { value: "review", $selected: selected }, "Code Review"],
  ];
  page(select(false));
  await readPage(desktop);
  fake.cdp.set("Page.createIsolatedWorld", () => ({ executionContextId: 9 }));
  fake.cdp.set("DOM.resolveNode", () => ({ object: { type: "object", objectId: "obj-1" } }));
  fake.cdp.set("Runtime.callFunctionOn", () => {
    page(select(true));
    return { result: { type: "boolean", value: true } };
  });
  const report = await prepare(desktop, { select: { element: "e1", values: ["Code Review"] } });
  assert.deepEqual(await commit(desktop, report), {
    result: {
      tab: "t1",
      origin: "https://example.com",
      effect: "none",
      selected: ["Code Review"],
      dialog: null,
      target: null,
      length_before: null,
      length_after: null,
    },
    error: null,
  });
  const keys = inputs().filter((c) => c.method === "Input.dispatchKeyEvent" && c.params["type"] === "keyDown");
  assert.equal(keys.map((c) => c.params["text"]).join(""), "Code Review");
  const call = fake.cdpCalls.find((c) => c.method === "Runtime.callFunctionOn");
  assert.deepEqual(call?.params, {
    objectId: "obj-1",
    functionDeclaration: SELECT_OPTIONS,
    arguments: [{ value: ["Code Review"] }],
    returnByValue: true,
  });
  assert.ok(fake.cdpCalls.some((c) => c.method === "Runtime.releaseObject" && c.params["objectId"] === "obj-1"));
  assert.deepEqual((await prepare(desktop, { select: { element: "e1", values: ["Missing"] } }, "p2")).error, null);
  assert.deepEqual(await commit(desktop, await prepare(desktop, { select: { element: "e1", values: ["Missing"] } }, "p3")), {
    result: null,
    error: "NOT_ACTIONABLE",
  });
});

test("upload gives the file input the paths Desktop resolved", async () => {
  const desktop = await actSession();
  page(["INPUT", { type: "file", "aria-label": "Attachment", $id: 70 }]);
  await readPage(desktop);
  const files = [{ path: "/Users/k/project/docs/raport.pdf", bytes: 52_311 }];
  const report = await prepare(desktop, { upload: { element: "e1", files } });
  assert.equal(report.report?.kind, "upload");
  assert.equal((await commit(desktop, report))["error"], null);
  assert.deepEqual(
    inputs().map((c) => [c.method, c.params]),
    [["DOM.setFileInputFiles", { files: ["/Users/k/project/docs/raport.pdf"], backendNodeId: 70 }]],
  );
});

test("a click that opens a page dialog answers at once with the dialog, other actions wait for it, and dialogRespond answers it", async () => {
  const desktop = await savePage();
  let release: () => void = () => undefined;
  stage.onRelease = () => {
    if (pageEnabled(undefined)) {
      setImmediate(() =>
        fake.onEvent.fire({ tabId: 7 }, "Page.javascriptDialogOpening", { url: PAGE_URL, message: "Delete the row?", type: "confirm" }),
      );
    }
    return new Promise((resolve) => {
      release = () => resolve({});
    });
  };
  assert.deepEqual(await commit(desktop, await prepare(desktop, CLICK_SAVE)), {
    result: { tab: "t1", origin: "https://example.com", effect: "dialog", selected: null, dialog: "confirm", target: null, length_before: null, length_after: null },
    error: null,
  });
  const order = fake.cdpCalls.map((c) => c.method);
  assert.ok(order.indexOf("Page.enable") < order.indexOf("Input.dispatchMouseEvent"));
  assert.equal((await prepare(desktop, CLICK_SAVE, "p2")).error, "DIALOG_OPEN");
  const answer = await prepare(desktop, { dialog_respond: { accept: true, prompt_text: null } }, "p3");
  assert.equal(answer.report?.kind, "delete");
  fake.cdp.set("Page.handleJavaScriptDialog", () => {
    release();
    return {};
  });
  assert.deepEqual(await commit(desktop, answer), {
    result: { tab: "t1", origin: "https://example.com", effect: "none", selected: null, dialog: "confirm", target: null, length_before: null, length_after: null },
    error: null,
  });
  assert.deepEqual(fake.cdpCalls.find((c) => c.method === "Page.handleJavaScriptDialog")?.params, { accept: true });
  assert.doesNotMatch(JSON.stringify(desktop.received), /Delete the row/);
});

test("with show_actions off a click that opens a page dialog answers at once, and dialogRespond answers it without focus emulation", async () => {
  const desktop = await savePage({ showActions: false });
  let dialogOpen = false;
  const blocked: (() => void)[] = [];
  fake.cdp.set("Emulation.setFocusEmulationEnabled", () => (dialogOpen ? new Promise((resolve) => blocked.push(() => resolve({}))) : {}));
  let release: () => void = () => undefined;
  stage.onRelease = () => {
    dialogOpen = true;
    setImmediate(() => fake.onEvent.fire({ tabId: 7 }, "Page.javascriptDialogOpening", { url: PAGE_URL, message: "Delete the row?", type: "confirm" }));
    return new Promise((resolve) => {
      release = () => resolve({});
    });
  };
  const started = Date.now();
  const clicked = await commit(desktop, await prepare(desktop, CLICK_SAVE));
  assert.equal((clicked["result"] as Record<string, unknown>)["effect"], "dialog");
  assert.ok(Date.now() - started < 2_000, `the click took ${Date.now() - started} ms`);
  assert.equal((await prepare(desktop, { press_key: { key: "ArrowDown", element: null } }, "p1b")).error, "DIALOG_OPEN");
  const answer = await prepare(desktop, { dialog_respond: { accept: true, prompt_text: null } }, "p2");
  fake.cdp.set("Page.handleJavaScriptDialog", () => {
    dialogOpen = false;
    blocked.splice(0).forEach((resume) => resume());
    release();
    return {};
  });
  const from = fake.cdpCalls.length;
  assert.equal((await commit(desktop, answer))["error"], null);
  assert.deepEqual(
    fake.cdpCalls.slice(from).filter((c) => c.method === "Emulation.setFocusEmulationEnabled" && c.params["enabled"] === true),
    [],
  );
  assert.equal(blocked.length, 0);
});

test("a dialog that opens between prepare and commit refuses the commit with DIALOG_OPEN before any focus emulation", async () => {
  const desktop = await savePage({ showActions: false });
  stage.focused = 31;
  fake.cdp.set("Emulation.setFocusEmulationEnabled", () => new Promise(() => undefined));
  const report = await prepare(desktop, { press_key: { key: "ArrowDown", element: "e1" } });
  assert.equal(report.error, null);
  fake.onEvent.fire({ tabId: 7 }, "Page.javascriptDialogOpening", { url: PAGE_URL, message: "Leave?", type: "alert" });
  await new Promise((resolve) => setTimeout(resolve, 10));
  const from = fake.cdpCalls.length;
  assert.deepEqual(await commit(desktop, report), { result: null, error: "DIALOG_OPEN" });
  assert.deepEqual(
    fake.cdpCalls.slice(from).filter((c) => c.method === "Emulation.setFocusEmulationEnabled"),
    [],
  );
  assert.deepEqual(inputs(), []);
});

test("wait for a time, for a text or for a navigation answers whether it came", async () => {
  const desktop = await savePage();
  assert.deepEqual(await commit(desktop, await prepare(desktop, { wait: { ms: 5, text: null, navigation: null } })), {
    result: { tab: "t1", met: true },
    error: null,
  });
  const text = await prepare(desktop, { wait: { ms: null, text: "save CHANGES", navigation: null } }, "p2");
  assert.equal(text.report?.kind, "read");
  assert.deepEqual(await commit(desktop, text), { result: { tab: "t1", met: true }, error: null });
  const navigation = await prepare(desktop, { wait: { ms: null, text: null, navigation: true } }, "p3");
  const done = commit(desktop, navigation);
  await waitFor(() => fake.cdpCalls.some((c) => c.method === "Page.enable"));
  await new Promise((resolve) => setTimeout(resolve, 10));
  fake.onEvent.fire({ tabId: 7 }, "Page.frameNavigated", { frame: { id: "main", url: PAGE_URL } });
  assert.deepEqual(await done, { result: { tab: "t1", met: true }, error: null });
  assert.deepEqual(inputs(), []);
});

test("navigate back steps to the previous history entry under the navigation guard", async () => {
  const desktop = await savePage();
  fake.cdp.set("Page.navigateToHistoryEntry", (call) => {
    assert.equal(call.params["entryId"], 11);
    const tab = fake.tabs.get(7);
    if (tab !== undefined) {
      tab.url = "https://example.com/previous";
    }
    setImmediate(() =>
      fake.onEvent.fire({ tabId: 7 }, "Page.frameNavigated", { frame: { id: "main", url: "https://example.com/previous" } }),
    );
    return {};
  });
  const report = await prepare(desktop, { navigate: { url: null, link: null, history: "back" } });
  assert.equal(report.report?.destination_origin, "https://example.com");
  assert.deepEqual(await commit(desktop, report), { result: { tab: "t1", origin: "https://example.com" }, error: null });
  const order = fake.cdpCalls.map((c) => c.method);
  assert.ok(order.indexOf("Fetch.enable") < order.indexOf("Page.navigateToHistoryEntry"));
  assert.ok(order.lastIndexOf("Fetch.disable") > order.indexOf("Page.navigateToHistoryEntry"));
});

test("closeTab closes a tab the person added once committed", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, { close_tab: {} });
  assert.deepEqual(await commit(desktop, report), { result: { tab: "t1" }, error: null });
  assert.ok(!fake.tabs.has(7));
});

test("an element in a frame session of an allowed origin is clicked in that session", async () => {
  const desktop = await actSession();
  page(["P", {}, "Host"]);
  fake.frameTargets.set(7, [{ sessionId: "S1", targetId: "T-S1", type: "iframe", url: "https://docs.example.org/embed", parent: null }]);
  fake.sessionSnapshots.set(
    "S1",
    domSnapshot({ url: "https://docs.example.org/embed", frameId: "F2", body: [["BUTTON", { $id: 5 }, "Embedded"]] }),
  );
  stage.ax = { 5: { role: "button", name: "Embedded" } };
  assert.equal(await readPage(desktop), "Host\n[Frame 1: https://docs.example.org]\n[Embedded](#e1)");
  const report = await prepare(desktop, CLICK_SAVE);
  assert.equal(report.report?.frame_origin, "https://docs.example.org");
  assert.equal((await commit(desktop, report))["error"], null);
  assert.deepEqual(
    inputs().map((c) => c.sessionId),
    ["S1", "S1"],
  );
  assert.ok(pageEnabled("S1") && pageEnabled(undefined), "both sessions report their dialogs");
});

test("pressKey with the focus in a frame of an origin the project does not allow is FRAME_OUT_OF_SCOPE", async () => {
  const desktop = await actSession();
  page(["P", {}, "Host"]);
  fake.frameTargets.set(7, [{ sessionId: "S9", targetId: "T-S9", type: "iframe", url: "https://evil.example/x", parent: null }]);
  fake.sessionSnapshots.set("S9", domSnapshot({ url: "https://evil.example/x", frameId: "F9", body: [["INPUT", { type: "text", $id: 8 }]] }));
  fake.cdp.set("Accessibility.getFullAXTree", (call) =>
    call.sessionId === "S9"
      ? { nodes: [{ backendDOMNodeId: 8, role: { value: "textbox" }, properties: [{ name: "focused", value: { value: true } }] }] }
      : { nodes: [] },
  );
  assert.equal((await prepare(desktop, { press_key: { key: "Enter", element: null } })).error, "FRAME_OUT_OF_SCOPE");
  assert.deepEqual(inputs(), []);
});

test("pressKey takes a focused node the AX tree marks ignored, so Enter in a password form stays a user step", async () => {
  const desktop = await actSession();
  page(["FORM", { action: "/login", method: "post" }, ["INPUT", { type: "password", $id: 61 }]]);
  fake.cdp.set("Accessibility.getFullAXTree", (call) =>
    call.sessionId === undefined
      ? { nodes: [{ backendDOMNodeId: 61, ignored: true, role: { value: "none" }, properties: [{ name: "focused", value: { value: true } }] }] }
      : { nodes: [] },
  );
  const report = await prepare(desktop, { press_key: { key: "Enter", element: null } });
  assert.equal(report.report?.user_step, "password");
});

test("Enter, Backspace and Delete with no focused element are NOT_ACTIONABLE, an arrow key goes", async () => {
  const desktop = await savePage();
  for (const [key, id] of [
    ["Enter", "p1"],
    ["Backspace", "p2"],
    ["Delete", "p3"],
  ] as const) {
    assert.equal((await prepare(desktop, { press_key: { key, element: null } }, id)).error, "NOT_ACTIONABLE", key);
  }
  const arrow = await prepare(desktop, { press_key: { key: "ArrowDown", element: null } }, "p4");
  assert.equal(arrow.error, null);
  assert.deepEqual(inputs(), []);
});

test("typing and a key press need the only focus of the tab, in every session, on the target", async () => {
  const desktop = await actSession();
  page(["LABEL", { for: "c" }, "Comment"], ["TEXTAREA", { id: "c", $id: 40 }]);
  stage.ax = { 40: { role: "textbox", name: "Comment" } };
  fake.frameTargets.set(7, [{ sessionId: "S1", targetId: "T-S1", type: "iframe", url: "https://docs.example.org/embed", parent: null }]);
  fake.sessionSnapshots.set("S1", domSnapshot({ url: "https://docs.example.org/embed", frameId: "F2", body: [["P", {}, "Embedded"]] }));
  await readPage(desktop);
  let frameFocus = false;
  const mainTree = fake.cdp.get("Accessibility.getFullAXTree");
  fake.cdp.set("Accessibility.getFullAXTree", (call) =>
    call.sessionId === "S1"
      ? { nodes: frameFocus ? [{ backendDOMNodeId: 9, role: { value: "textbox" }, properties: [{ name: "focused", value: { value: true } }] }] : [] }
      : (mainTree?.(call) ?? { nodes: [] }),
  );
  const typing = await prepare(desktop, { type: { element: "e1", text: "x", replace: false } });
  frameFocus = true;
  assert.deepEqual(await commit(desktop, typing), { result: null, error: "NOT_ACTIONABLE" });
  stage.focused = 40;
  const key = await prepare(desktop, { press_key: { key: "ArrowDown", element: null } }, "p2");
  assert.equal(key.error, null);
  assert.deepEqual(await commit(desktop, key), { result: null, error: "TARGET_CHANGED" });
  assert.deepEqual(inputs(), []);
  frameFocus = false;
  assert.equal((await commit(desktop, await prepare(desktop, { press_key: { key: "ArrowDown", element: null } }, "p3")))["error"], null);
  assert.equal(inputs().length, 2);
});

async function commentWithFrame(desktop: FakeDesktop, code: number): Promise<void> {
  page(["LABEL", { for: "c" }, "Comment"], ["TEXTAREA", { id: "c", $id: 40 }]);
  stage.ax = { 40: { role: "textbox", name: "Comment" } };
  fake.frameTargets.set(7, [{ sessionId: "S1", targetId: "T-S1", type: "iframe", url: "https://docs.example.org/embed", parent: null }]);
  fake.sessionSnapshots.set("S1", domSnapshot({ url: "https://docs.example.org/embed", frameId: "F2", body: [["P", {}, "Embedded"]] }));
  await readPage(desktop);
  fake.cdpErrors.set("S1:Accessibility.getFullAXTree", { code, message: code === -32001 ? "Session with given id not found." : "Internal error" });
}

function frameTreeReads(): number {
  return fake.cdpCalls.filter((c) => c.method === "Accessibility.getFullAXTree" && c.sessionId === "S1").length;
}

test("a dead frame session does not stop a type into a field of the main page and leaves the frame list", async () => {
  const desktop = await actSession();
  await commentWithFrame(desktop, -32001);
  const first = await prepare(desktop, { type: { element: "e1", text: "x", replace: false } });
  assert.equal((await commit(desktop, first))["error"], null);
  assert.deepEqual(
    inputs().map((c) => c.method),
    ["Input.insertText"],
  );
  assert.equal(frameTreeReads(), 1);
  const second = await prepare(desktop, { type: { element: "e1", text: "y", replace: false } }, "p2");
  assert.equal((await commit(desktop, second))["error"], null);
  assert.equal(frameTreeReads(), 1);
});

test("another CDP error in a frame session still fails the action", async () => {
  const desktop = await actSession();
  await commentWithFrame(desktop, -32000);
  const report = await prepare(desktop, { type: { element: "e1", text: "x", replace: false } });
  assert.deepEqual(await commit(desktop, report), { result: null, error: "ACTION_FAILED" });
  assert.deepEqual(inputs(), []);
});

function frameFocus(sessionId: string, url: string): void {
  fake.frameTargets.set(7, [{ sessionId, targetId: `T-${sessionId}`, type: "iframe", url, parent: null }]);
  fake.sessionSnapshots.set(sessionId, domSnapshot({ url, frameId: `F-${sessionId}`, body: [["INPUT", { type: "text", $id: 8 }]] }));
  const mainTree = fake.cdp.get("Accessibility.getFullAXTree");
  fake.cdp.set("Accessibility.getFullAXTree", (call) =>
    call.sessionId === sessionId
      ? { nodes: [{ backendDOMNodeId: 8, role: { value: "textbox" }, properties: [{ name: "focused", value: { value: true } }] }] }
      : (mainTree?.(call) ?? { nodes: [] }),
  );
}

test("a key press without a ref is NOT_ACTIONABLE when the focus lookup met a dead frame session, and sends nothing", async () => {
  const desktop = await savePage();
  frameFocus("S9", "https://evil.example/x");
  fake.cdpErrors.set("S9:Accessibility.getFullAXTree", { code: -32001, message: "Session with given id not found." });
  assert.equal((await prepare(desktop, { press_key: { key: "ArrowDown", element: null } })).error, "NOT_ACTIONABLE");
  assert.deepEqual(inputs(), []);
});

test("a frame session that dies between prepare and commit makes a key press without a ref NOT_ACTIONABLE", async () => {
  const desktop = await savePage();
  fake.frameTargets.set(7, [{ sessionId: "S9", targetId: "T-S9", type: "iframe", url: "https://evil.example/x", parent: null }]);
  const report = await prepare(desktop, { press_key: { key: "ArrowDown", element: null } });
  assert.equal(report.error, null);
  fake.cdpErrors.set("S9:Accessibility.getFullAXTree", { code: -32001, message: "Session with given id not found." });
  assert.deepEqual(await commit(desktop, report), { result: null, error: "NOT_ACTIONABLE" });
  assert.deepEqual(inputs(), []);
});

test("a frame session that dies after the commit's check makes a key press without a ref NOT_ACTIONABLE before the key", async () => {
  const desktop = await savePage();
  fake.frameTargets.set(7, [{ sessionId: "S9", targetId: "T-S9", type: "iframe", url: "https://evil.example/x", parent: null }]);
  const report = await prepare(desktop, { press_key: { key: "ArrowDown", element: null } });
  assert.equal(report.error, null);
  let reads = 0;
  fake.cdp.set("Accessibility.getFullAXTree", (call) => {
    if (call.sessionId === "S9" && ++reads === 2) {
      throw new Error(JSON.stringify({ code: -32001, message: "Session with given id not found." }));
    }
    return { nodes: [] };
  });
  assert.deepEqual(await commit(desktop, report), { result: null, error: "NOT_ACTIONABLE" });
  assert.equal(reads, 2);
  assert.deepEqual(inputs(), []);
});

test("a frame that attaches between prepare and commit with the focus in it stops a key press without a ref", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, { press_key: { key: "ArrowDown", element: null } });
  assert.equal(report.error, null);
  frameFocus("S9", "https://evil.example/x");
  assert.deepEqual(await commit(desktop, report), { result: null, error: "FRAME_OUT_OF_SCOPE" });
  assert.deepEqual(inputs(), []);
});

test("a key press with a ref goes past a dead frame session", async () => {
  const desktop = await actSession();
  await commentWithFrame(desktop, -32001);
  const report = await prepare(desktop, { press_key: { key: "ArrowDown", element: "e1" } });
  assert.equal((await commit(desktop, report))["error"], null);
  assert.equal(inputs().length, 2);
});

test("with the focus in a frame whose session is dead, a type into a field of the main page sends nothing", async () => {
  const desktop = await actSession();
  await commentWithFrame(desktop, -32001);
  fake.cdp.set("DOM.focus", () => {
    stage.focused = null;
    return {};
  });
  const report = await prepare(desktop, { type: { element: "e1", text: "x", replace: false } });
  assert.deepEqual(await commit(desktop, report), { result: null, error: "NOT_ACTIONABLE" });
  assert.deepEqual(inputs(), []);
});

test("wait for a text finds it in a frame session of an allowed origin, not in one of another origin", async () => {
  const desktop = await savePage();
  fake.frameTargets.set(7, [
    { sessionId: "S1", targetId: "T-S1", type: "iframe", url: "https://docs.example.org/embed", parent: null },
    { sessionId: "S2", targetId: "T-S2", type: "iframe", url: "https://evil.example/x", parent: null },
  ]);
  fake.sessionSnapshots.set("S1", domSnapshot({ url: "https://docs.example.org/embed", frameId: "F1", body: [["P", {}, "Saved in frame"]] }));
  fake.sessionSnapshots.set("S2", domSnapshot({ url: "https://evil.example/x", frameId: "F2", body: [["P", {}, "Evil marker"]] }));
  const inFrame = await prepare(desktop, { wait: { ms: null, text: "saved in frame", navigation: null } });
  assert.deepEqual(await commit(desktop, inFrame), { result: { tab: "t1", met: true }, error: null });
  fake.frameTargets.set(7, [{ sessionId: "S2", targetId: "T-S2", type: "iframe", url: "https://evil.example/x", parent: null }]);
  const elsewhere = commit(desktop, await prepare(desktop, { wait: { ms: null, text: "Evil marker", navigation: null } }, "p2"));
  assert.deepEqual(await elsewhere, { result: { tab: "t1", met: false }, error: null });
});

test("two commits on one tab run one after the other, and the second meets the first's invalidation", async () => {
  const desktop = await savePage();
  const first = await prepare(desktop, CLICK_SAVE, "p1");
  const second = await prepare(desktop, { click: { element: "e2", button: "left", click_count: 1 } }, "p2");
  let release: () => void = () => undefined;
  stage.onRelease = () => {
    stage.onRelease = null;
    return new Promise((resolve) => {
      release = () => resolve({});
    });
  };
  const clock = { setTimeout: (run: () => void, ms: number) => setTimeout(run, ms), clearTimeout: (h: unknown) => clearTimeout(h as number) };
  const context = {
    frames: new FrameSessions(),
    navigation: { clock, now: () => now },
    watch: new PageWatch(),
    env: { link: null, clock },
  };
  const digest = (report: Bodies["op.prepared"]) => ({ prepare_id: report.prepare_id, action_digest: report.report?.action_digest ?? "" });
  const one = commitAction("s1", digest(first), context);
  const two = commitAction("s1", digest(second), context);
  await waitFor(() => inputs().length === 2);
  await new Promise((resolve) => setTimeout(resolve, 50));
  assert.equal(inputs().length, 2, "the second commit waits for the first");
  release();
  assert.equal((await one).error, null);
  assert.deepEqual(await two, { result: null, error: "NOT_PREPARED" });
  assert.equal(inputs().length, 2);
});

test("a history step to a site the session does not allow is refused before the history moves", async () => {
  const desktop = await savePage();
  fake.cdp.set("Page.getNavigationHistory", () => ({
    currentIndex: 1,
    entries: [
      { id: 11, url: "https://evil.example/", title: "", transitionType: "link" },
      { id: 12, url: PAGE_URL, title: "", transitionType: "link" },
    ],
  }));
  const report = await prepare(desktop, { navigate: { url: null, link: null, history: "back" } });
  assert.deepEqual(await commit(desktop, report), { result: null, error: "ORIGIN_NOT_ALLOWED" });
  assert.ok(!fake.cdpCalls.some((c) => c.method === "Page.navigateToHistoryEntry"));
});

test("in ask mode a navigate to a new site raises the site approval at the preparation, with the address only when the agent built it", async () => {
  const desktop = await actSession();
  page(["A", { href: "https://linked.example/doc", $id: 41 }, "Docs"]);
  stage.ax = { 41: { role: "link", name: "Docs" } };
  assert.equal(await readPage(desktop), "[Docs](#e1)");
  desktop.policy("s1", { level: "act", sites: { mode: "ask", rules: ["https://example.com"] } });
  await waitFor(() => session()?.sites.mode === "ask");
  const built = await prepare(desktop, { navigate: { url: "https://new.example/search?q=1", link: null, history: null } }, "p1");
  assert.deepEqual(built, { prepare_id: "p1", report: null, error: "CONSENT_PENDING" });
  const linked = await prepare(desktop, { navigate: { url: null, link: "e1", history: null } }, "p2");
  assert.deepEqual(linked, { prepare_id: "p2", report: null, error: "CONSENT_PENDING" });
  assert.deepEqual(session()?.consents, [
    { origin: "https://new.example", address: "https://new.example/search?q=1" },
    { origin: "https://linked.example", address: null },
  ]);
  const listed = await prepare(desktop, { navigate: { url: "https://example.com/", link: null, history: null } }, "p3");
  assert.equal(listed.error, null);
  desktop.policy("s1", { level: "act", sites: { mode: "list", rules: ["https://example.com"] } });
  await waitFor(() => session()?.sites.mode === "list");
  const refused = await prepare(desktop, { navigate: { url: "https://other.example/", link: null, history: null } }, "p4");
  assert.equal(refused.error, "ORIGIN_NOT_ALLOWED");
  assert.ok(!fake.cdpCalls.some((c) => c.method === "Page.navigate"));
});

function actState(): ActState {
  return (fake.session.data.get("act") as ActState | undefined) ?? { requests: [], steps: [], now: null, history: [], offers: [] };
}

function askConsent(desktop: FakeDesktop, report: Bodies["op.prepared"], consentId = "k1", taskAllowed = true, digest?: string): void {
  desktop.send(
    "consent.request",
    { consent_id: consentId, prepare_id: report.prepare_id, action_digest: digest ?? report.report?.action_digest, task_allowed: taskAllowed },
    { session: "s1" },
  );
}

async function settle(): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 20));
}

test("a consent request shows the extension's own prepared action in the panel, puts ? on the badge and tells Desktop the tab waits", async () => {
  const desktop = await actSession();
  page(["FORM", { action: "/issues", method: "post" }, ["LABEL", { for: "c" }, "Comment"], ["TEXTAREA", { id: "c", $id: 40, $value: "draft" }]]);
  stage.ax = { 40: { role: "textbox", name: "Comment" } };
  await readPage(desktop);
  const report = await prepare(desktop, { type: { element: "e1", text: "Gotowe, PR #12", replace: false } });
  const events = desktop.events.length;
  askConsent(desktop, report);
  await waitFor(() => actState().requests.length === 1);
  const [request] = actState().requests;
  assert.deepEqual(
    { ...request, digest: request?.digest === report.report?.action_digest },
    {
      consentId: "k1",
      session: "s1",
      prepareId: "p1",
      tab: "t1",
      digest: true,
      taskAllowed: true,
      view: {
        action: { type: { element: "e1", text: "Gotowe, PR #12", replace: false } },
        kind: "input",
        name: "Comment",
        topOrigin: "https://example.com",
        frameOrigin: "https://example.com",
        destinationOrigin: null,
        address: null,
        pageTitle: "Example page",
        row: "Comment",
        fields: [{ name: "Comment", length: 5 }],
      },
      crop: null,
    },
  );
  assert.equal(fake.badge, "?");
  await waitFor(() => desktop.events.length > events);
  assert.deepEqual(desktop.events.slice(events), [{ kind: "consent.pending", tab: "t1", origin: null, title: null, blocker: null }]);
  assert.doesNotMatch(JSON.stringify(desktop.received), /Gotowe|draft/);
});

test("the panel's answer goes to Desktop with the digest the panel showed, closes the window and clears the badge", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, CLICK_SAVE);
  askConsent(desktop, report);
  await waitFor(() => actState().requests.length === 1);
  const digest = report.report?.action_digest ?? "";
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "answer", consentId: "k1", digest, answer: "task" }), {
    ok: true,
    detail: "task",
  });
  await waitFor(() => desktop.answers.length === 1);
  assert.deepEqual(desktop.answers, [{ session: "s1", consent_id: "k1", action_digest: digest, answer: "task" }]);
  assert.deepEqual(actState().requests, []);
  assert.equal(fake.badge, "");
  assert.equal((await commit(desktop, report))["error"], null, "an answer leaves the prepared action to Desktop's commit");
});

test("an answer with another digest, a task answer Desktop did not offer, or one for a closed window sends nothing", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, CLICK_SAVE);
  askConsent(desktop, report, "k1", false);
  await waitFor(() => actState().requests.length === 1);
  const digest = report.report?.action_digest ?? "";
  const other = Buffer.alloc(32, 7).toString("base64url");
  await assert.rejects(controller.handlePanelRequest({ cmd: "answer", consentId: "k1", digest: other, answer: "once" }), /no longer waiting/);
  await assert.rejects(controller.handlePanelRequest({ cmd: "answer", consentId: "k1", digest, answer: "task" }), /only be allowed once/);
  await assert.rejects(controller.handlePanelRequest({ cmd: "answer", consentId: "k9", digest, answer: "deny" }), /no longer waiting/);
  assert.equal(actState().requests.length, 1);
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "answer", consentId: "k1", digest, answer: "deny" }), { ok: true, detail: "deny" });
  await assert.rejects(controller.handlePanelRequest({ cmd: "answer", consentId: "k1", digest, answer: "once" }), /no longer waiting/);
  await settle();
  assert.deepEqual(
    desktop.answers.map((a) => a["answer"]),
    ["deny"],
  );
});

test("a delete never offers the task answer, even when Desktop allows it", async () => {
  const desktop = await actSession();
  page(["TR", {}, ["TD", {}, "Row 12 of the report"], ["TD", {}, ["BUTTON", { $id: 31 }, "Delete comment"]]]);
  stage.ax = { 31: { role: "button", name: "Delete comment" } };
  await readPage(desktop);
  const report = await prepare(desktop, { click: { element: "e1", button: "left", click_count: 1 } });
  assert.equal(report.report?.kind, "delete");
  askConsent(desktop, report, "k1", true);
  await waitFor(() => actState().requests.length === 1);
  const [request] = actState().requests;
  assert.equal(request?.taskAllowed, false);
  assert.equal(request?.view.row, "Row 12 of the report Delete comment");
  const digest = report.report?.action_digest ?? "";
  await assert.rejects(controller.handlePanelRequest({ cmd: "answer", consentId: "k1", digest, answer: "task" }), /only be allowed once/);
});

test("a consent request for an unknown prepare, another digest or an expired prepare opens no window and gets no answer", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, CLICK_SAVE, "p1", 1_000);
  const events = desktop.events.length;
  askConsent(desktop, { ...report, prepare_id: "never" });
  askConsent(desktop, report, "k2", true, Buffer.alloc(32, 7).toString("base64url"));
  now += 1_001;
  askConsent(desktop, report, "k3");
  await settle();
  assert.deepEqual(actState().requests, []);
  assert.equal(desktop.events.length, events);
  assert.deepEqual(desktop.answers, []);
  assert.deepEqual(desktop.errors, []);
  assert.equal(status().state, "ready");
});

test("op.cancel, another action on the tab and Stop close the window without an answer", async () => {
  const desktop = await savePage();
  const first = await prepare(desktop, CLICK_SAVE, "p1");
  askConsent(desktop, first, "k1");
  await waitFor(() => actState().requests.length === 1);
  desktop.send("op.cancel", { prepare_id: "p1" }, { session: "s1" });
  await waitFor(() => actState().requests.length === 0);

  const second = await prepare(desktop, CLICK_SAVE, "p2");
  const cancel = await prepare(desktop, { click: { element: "e2", button: "left", click_count: 1 } }, "p3");
  askConsent(desktop, second, "k2");
  await waitFor(() => actState().requests.length === 1);
  assert.equal((await commit(desktop, cancel))["error"], null);
  assert.deepEqual(actState().requests, []);

  const third = await prepare(desktop, CLICK_SAVE, "p4");
  askConsent(desktop, third, "k3");
  await waitFor(() => actState().requests.length === 1);
  await controller.handlePanelRequest({ cmd: "stop" });
  assert.deepEqual(actState().requests, []);
  assert.equal(fake.badge, "!");
  assert.deepEqual(desktop.answers, []);
});

test("a repeated request with the same consent id replaces the window, a second one queues behind it", async () => {
  const desktop = await savePage();
  const first = await prepare(desktop, CLICK_SAVE, "p1");
  askConsent(desktop, first, "k1");
  await waitFor(() => actState().requests.length === 1);
  const again = await prepare(desktop, CLICK_SAVE, "p2");
  askConsent(desktop, again, "k1");
  const cancel = await prepare(desktop, { click: { element: "e2", button: "left", click_count: 1 } }, "p3");
  askConsent(desktop, cancel, "k2");
  await waitFor(() => actState().requests.length === 2);
  assert.deepEqual(
    actState().requests.map((r) => [r.consentId, r.prepareId, r.view.name]),
    [
      ["k1", "p2", "Save changes"],
      ["k2", "p3", "Cancel"],
    ],
  );
});

test("a prepare with a user step shows the step for its tab until the next prepare there without one", async () => {
  const desktop = await actSession();
  page(["INPUT", { type: "password", "aria-label": "Password", $id: 43 }], ["BUTTON", { $id: 44 }, "Next"]);
  stage.ax = { 43: { role: "textbox", name: "Password" }, 44: { role: "button", name: "Next" } };
  await readPage(desktop);
  const step = await prepare(desktop, { type: { element: "e1", text: "x", replace: false } });
  assert.equal(step.report?.user_step, "password");
  assert.deepEqual(actState().steps, [{ session: "s1", tab: "t1", step: "password", origin: "https://example.com" }]);
  askConsent(desktop, step);
  await settle();
  assert.deepEqual(actState().requests, [], "a user step never gets a consent window");
  await prepare(desktop, { click: { element: "e2", button: "left", click_count: 1 } }, "p2");
  assert.deepEqual(actState().steps, []);
});

test("while a commit runs the panel shows the action it carries out, and nothing after it", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, CLICK_SAVE);
  let shown: ActState["now"] = null;
  stage.onRelease = async () => {
    shown = actState().now;
    return {};
  };
  assert.equal((await commit(desktop, report))["error"], null);
  assert.deepEqual(
    (shown as ActState["now"]) === null ? null : { session: shown!.session, name: shown!.view.name, action: shown!.view.action },
    { session: "s1", name: "Save changes", action: CLICK_SAVE },
  );
  assert.equal(actState().now, null);
});

test("each read and action leaves one history entry with its result, site and time, a repeat counts on the last entry and moves its time", async () => {
  const desktop = await savePage();
  const site = "https://example.com";
  assert.deepEqual(actState().history, [{ session: "s1", text: "Reading the page", outcome: "done", count: 1, at: 1_000_000, origin: site }]);
  now += 2_500;
  await readPage(desktop);
  assert.deepEqual(actState().history, [{ session: "s1", text: "Reading the page", outcome: "done", count: 2, at: 1_002_500, origin: site }]);
  await result(desktop, desktop.call("s1", "list_tabs", null));
  now += 1_000;
  assert.equal((await commit(desktop, await prepare(desktop, CLICK_SAVE)))["error"], null);
  assert.deepEqual(actState().history, [
    { session: "s1", text: "Reading the page", outcome: "done", count: 2, at: 1_002_500, origin: site },
    { session: "s1", text: "Listing tabs", outcome: "done", count: 1, at: 1_002_500, origin: "" },
    { session: "s1", text: 'Clicking "Save changes"', outcome: "done", count: 1, at: 1_003_500, origin: site },
  ]);
});

test("a failed action keeps its error code, a denied one says denied and a user step says whose step it is", async () => {
  const desktop = await savePage();
  stage.hit = () => 32;
  assert.equal((await commit(desktop, await prepare(desktop, CLICK_SAVE)))["error"], "TARGET_OBSCURED");
  stage.hit = null;
  const report = await prepare(desktop, CLICK_SAVE, "p2");
  askConsent(desktop, report);
  await waitFor(() => actState().requests.length === 1);
  await controller.handlePanelRequest({ cmd: "answer", consentId: "k1", digest: report.report?.action_digest ?? "", answer: "deny" });
  assert.deepEqual(
    actState().history.map((h) => [h.text, h.outcome]),
    [
      ["Reading the page", "done"],
      ['Clicking "Save changes"', "TARGET_OBSCURED"],
      ['Clicking "Save changes"', "denied"],
    ],
  );
  page(["INPUT", { type: "password", "aria-label": "Password", $id: 43 }]);
  stage.ax = { 43: { role: "textbox", name: "Password" } };
  const password = /#(e\d+)/.exec(await readPage(desktop))?.[1];
  assert.equal((await prepare(desktop, { type: { element: password, text: "hunter2", replace: false } }, "p3")).report?.user_step, "password");
  assert.deepEqual(actState().history.at(-1), {
    session: "s1",
    text: 'Typing 7 characters in "Password"',
    outcome: "user_step",
    count: 1,
    at: now,
    origin: "https://example.com",
  });
});

test("Deny of a site in the panel tells Desktop with site.denied and leaves a denied entry in the history", async () => {
  const desktop = await actSession();
  page(["A", { href: "https://linked.example/doc", $id: 41 }, "Docs"]);
  stage.ax = { 41: { role: "link", name: "Docs" } };
  await readPage(desktop);
  desktop.policy("s1", { level: "act", sites: { mode: "ask", rules: ["https://example.com"] } });
  await waitFor(() => session()?.sites.mode === "ask");
  const built = await prepare(desktop, { navigate: { url: "https://new.example/search?q=1", link: null, history: null } });
  assert.equal(built.error, "CONSENT_PENDING");
  await controller.handlePanelRequest({ cmd: "consent", origin: "https://new.example", address: "https://new.example/search?q=1", allow: false });
  await waitFor(() => desktop.events.some((e) => e["kind"] === "site.denied"));
  assert.deepEqual(
    desktop.events.find((e) => e["kind"] === "site.denied"),
    { kind: "site.denied", tab: null, origin: "https://new.example", title: null, blocker: null },
  );
  assert.doesNotMatch(JSON.stringify(desktop.received), /q=1/);
  assert.deepEqual(actState().history.at(-1), { session: "s1", text: "Site new.example", outcome: "denied", count: 1, at: now, origin: "https://new.example" });
});

test("site.request from Desktop puts its site in the panel prompt without an address, unless the site was declined or the frame names another session", async () => {
  const desktop = await actSession();
  desktop.policy("s1", { level: "act", sites: { mode: "ask", rules: ["https://example.com"] } });
  await waitFor(() => session()?.sites.mode === "ask");
  desktop.send("site.request", { origin: "http://homeassistant.local:8123" }, { session: "other" });
  desktop.send("site.request", { origin: "http://homeassistant.local:8123" }, { session: "s1" });
  await waitFor(() => (session()?.consents.length ?? 0) > 0);
  assert.deepEqual(session()?.consents, [{ origin: "http://homeassistant.local:8123", address: null }]);
  assert.equal(fake.badge, "?");
  await controller.handlePanelRequest({ cmd: "consent", origin: "http://homeassistant.local:8123", address: null, allow: false });
  desktop.send("site.request", { origin: "http://homeassistant.local:8123" }, { session: "s1" });
  desktop.send("site.request", { origin: "https://example.com" }, { session: "s1" });
  await settle();
  assert.deepEqual(session()?.consents, []);
});

test("the history lives in the session storage until the session ends and never reaches the local storage", async () => {
  const desktop = await savePage();
  assert.equal((await commit(desktop, await prepare(desktop, CLICK_SAVE)))["error"], null);
  assert.equal(actState().history.length, 2);
  assert.doesNotMatch(JSON.stringify([...fake.local.data]), /Reading the page|Save changes|history/i);
  await controller.handlePanelRequest({ cmd: "end" });
  assert.deepEqual(actState().history, []);
  assert.doesNotMatch(JSON.stringify([...fake.local.data]), /Reading the page|Save changes|history/i);
});

test("an answer after the prepared action expired closes the window and sends nothing", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, CLICK_SAVE, "p1", 1_000);
  askConsent(desktop, report);
  await waitFor(() => actState().requests.length === 1);
  now += 1_001;
  const digest = report.report?.action_digest ?? "";
  await assert.rejects(controller.handlePanelRequest({ cmd: "answer", consentId: "k1", digest, answer: "once" }), /no longer waiting/);
  assert.deepEqual(actState().requests, []);
  assert.equal(fake.badge, "");
  await settle();
  assert.deepEqual(desktop.answers, []);
});

test("a stop by Chrome's Cancel bar closes the windows, and an answer while the session is stopped sends nothing", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, CLICK_SAVE);
  askConsent(desktop, report);
  await waitFor(() => actState().requests.length === 1);
  const shown = actState().requests[0];
  await controller.debuggerDetached(7, "canceled_by_user");
  assert.equal(session()?.stoppedBy, "chrome_bar");
  assert.deepEqual(actState().requests, []);
  const digest = report.report?.action_digest ?? "";
  await assert.rejects(controller.handlePanelRequest({ cmd: "answer", consentId: shown?.consentId ?? "", digest, answer: "task" }), /paused/);
  await settle();
  assert.deepEqual(desktop.answers, []);
  assert.deepEqual(await commit(desktop, report), { result: null, error: "NOT_PREPARED" });
});

test("a consent request that arrives while the session is stopped opens no window", async () => {
  const desktop = await savePage();
  const report = await prepare(desktop, CLICK_SAVE);
  await controller.debuggerDetached(7, "canceled_by_user");
  askConsent(desktop, report);
  await settle();
  assert.deepEqual(actState().requests, []);
});

test("a main-frame navigation of the tab clears its user step", async () => {
  const desktop = await actSession();
  page(["INPUT", { type: "password", "aria-label": "Password", $id: 43 }]);
  stage.ax = { 43: { role: "textbox", name: "Password" } };
  await readPage(desktop);
  await prepare(desktop, { type: { element: "e1", text: "x", replace: false } });
  assert.equal(actState().steps.length, 1);
  fake.onEvent.fire({ tabId: 7, sessionId: "S9" }, "Page.frameNavigated", { frame: { id: "child", parentId: "main", url: PAGE_URL } });
  await settle();
  assert.equal(actState().steps.length, 1, "a frame's navigation keeps the step");
  fake.onEvent.fire({ tabId: 7 }, "Page.frameNavigated", { frame: { id: "main", url: "https://example.com/signed-in" } });
  await waitFor(() => actState().steps.length === 0);
});

const SCREEN_SITE = "https://example.com";
const SCREEN_PAGE: DomNode[] = [
  ["INPUT", { $id: 21, "aria-label": "Street", autocomplete: "shipping street-address", $box: "10,10,20,10" }],
  ["CANVAS", { $id: 22, $box: "40,10,50,30" }],
  ["BUTTON", { $id: 23, $box: "0,40,30,10" }, "Save"],
];
const GRID = 22;

function viewMetrics(pageX = 0, pageY = 0, scale = 1, ratio = 1): unknown {
  const viewport = { pageX, pageY, clientWidth: 100, clientHeight: 50 };
  const device = { pageX: pageX * ratio, pageY: pageY * ratio, clientWidth: 100 * ratio, clientHeight: 50 * ratio };
  return { layoutViewport: device, cssLayoutViewport: viewport, cssVisualViewport: { ...viewport, offsetX: 0, offsetY: 0, scale, zoom: 1 } };
}

async function screenPage(sites: string[] = [SCREEN_SITE], body: DomNode[] = SCREEN_PAGE, capabilities = ["act.screenshots"], showActions = true): Promise<FakeDesktop> {
  const desktop = await actSession({ screenSites: sites, capabilities, showActions });
  page(...body);
  stage.ax = { 21: { role: "textbox", name: "Name" }, 22: { role: "generic", name: "Grid" }, 23: { role: "button", name: "Save" } };
  fake.cdp.set("Page.getLayoutMetrics", () => viewMetrics());
  fake.cdp.set("Page.captureScreenshot", () => ({ data: Buffer.from("PNG").toString("base64") }));
  fake.cdp.set("Page.createIsolatedWorld", () => ({ executionContextId: 5 }));
  fake.cdp.set("DOM.resolveNode", () => ({ object: { type: "object", objectId: "doc-1" } }));
  fake.cdp.set("Runtime.callFunctionOn", () => ({ result: { type: "string", value: "visible" } }));
  return desktop;
}

async function flagSites(desktop: FakeDesktop, sites: string[]): Promise<void> {
  desktop.send("session.pages", { sensitive_pages: [], show_actions: true, work_from_screenshots: sites }, { session: "s1" });
  await waitFor(() => session()?.screenshotSites.join() === sites.join());
}

async function screenshot(desktop: FakeDesktop): Promise<void> {
  assert.equal((await result(desktop, desktop.call("s1", "screenshot", "t1")))["error"], null);
}

function clickAt(coordinate: [number, number], clickCount = 1, modifiers: string[] = []): Record<string, unknown> {
  return { click_point: { coordinate, click_count: clickCount, modifiers } };
}

function hitAt(node: number): void {
  stage.hit = () => node;
}

test("a point click without a screenshot of the tab, outside its image or after the view or the page changed is SCREENSHOT_OUTDATED and sends no input", async () => {
  const desktop = await screenPage();
  hitAt(GRID);
  assert.equal((await prepare(desktop, clickAt([60, 20]), "p0")).error, "SCREENSHOT_OUTDATED");
  await screenshot(desktop);
  for (const [id, point] of [
    ["p1", [100, 20]],
    ["p2", [60, 50]],
  ] as const) {
    assert.equal((await prepare(desktop, clickAt([...point]), id)).error, "SCREENSHOT_OUTDATED", point.join());
  }
  fake.cdp.set("Page.getLayoutMetrics", () => viewMetrics(0, 30));
  assert.equal((await prepare(desktop, clickAt([60, 20]), "p3")).error, "SCREENSHOT_OUTDATED");
  fake.cdp.set("Page.getLayoutMetrics", () => viewMetrics());
  fake.frameTrees.set("7", { frameTree: { frame: { id: "main", loaderId: "L2" } } });
  assert.equal((await prepare(desktop, clickAt([60, 20]), "p4")).error, "SCREENSHOT_OUTDATED");
  assert.deepEqual(inputs(), []);
});

test("a page zoomed in by pinch takes no screenshot and acts at no point", async () => {
  const desktop = await screenPage();
  hitAt(GRID);
  fake.cdp.set("Page.getLayoutMetrics", () => viewMetrics(0, 0, 1.5));
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), { result: null, error: "SCREENSHOT_OUTDATED" });
  fake.cdp.set("Page.getLayoutMetrics", () => viewMetrics());
  await screenshot(desktop);
  fake.cdp.set("Page.getLayoutMetrics", () => viewMetrics(0, 0, 1.5));
  assert.equal((await prepare(desktop, clickAt([60, 20]), "p1")).error, "SCREENSHOT_OUTDATED");
  assert.deepEqual(await result(desktop, desktop.call("s1", "scroll", "t1", null, { direction: "down", coordinate: [60, 20] })), {
    result: null,
    error: "SCREENSHOT_OUTDATED",
  });
  assert.deepEqual(inputs(), []);
  assert.equal(fake.cdpCalls.filter((c) => c.method === "Input.dispatchMouseEvent").length, 0);
});

test("a point on a painted part of the screenshot or in a document of a site that does not work from screenshots is NOT_ACTIONABLE", async () => {
  const desktop = await screenPage();
  await screenshot(desktop);
  hitAt(21);
  assert.equal((await prepare(desktop, clickAt([15, 15]), "p1")).error, "NOT_ACTIONABLE");
  hitAt(23);
  assert.equal((await prepare(desktop, clickAt([10, 45]), "p2")).error, null);
  await flagSites(desktop, ["https://docs.example.org"]);
  await screenshot(desktop);
  assert.equal((await prepare(desktop, clickAt([10, 45]), "p3")).error, "NOT_ACTIONABLE");
  assert.deepEqual(inputs(), []);
});

test("a point click maps the image pixel to the viewport in proportion, finds the node there and presses it with shift and a double click", async () => {
  const desktop = await screenPage();
  canvas.width = 200;
  canvas.height = 100;
  fake.cdp.set("Page.getLayoutMetrics", () => viewMetrics(30, 1200));
  await screenshot(desktop);
  hitAt(GRID);
  const report = await prepare(desktop, clickAt([120, 40], 2, ["shift"]));
  assert.equal(report.error, null);
  assert.deepEqual([report.report?.kind, report.report?.frame_origin, report.report?.user_step], ["interact", SCREEN_SITE, null]);
  assert.deepEqual(fake.cdpCalls.find((c) => c.method === "DOM.getNodeForLocation")?.params, {
    x: 90,
    y: 1220,
    includeUserAgentShadowDOM: false,
    ignorePointerEventsNone: false,
  });
  const from = fake.cdpCalls.length;
  assert.deepEqual(await commit(desktop, report), {
    result: {
      tab: "t1",
      origin: SCREEN_SITE,
      effect: "none",
      selected: null,
      dialog: null,
      target: { role: "generic", name: "Grid" },
      length_before: null,
      length_after: null,
      frame_origin: SCREEN_SITE,
    },
    error: null,
  });
  const press = { x: 60, y: 20, button: "left", modifiers: 8 };
  assert.deepEqual(
    inputs().map((c) => c.params),
    [
      { type: "mouseMoved", x: 60, y: 20, modifiers: 8 },
      { type: "mousePressed", ...press, clickCount: 1 },
      { type: "mouseReleased", ...press, clickCount: 1 },
      { type: "mousePressed", ...press, clickCount: 2 },
      { type: "mouseReleased", ...press, clickCount: 2 },
    ],
  );
  assert.ok(inputs().every((c) => c.sessionId === undefined));
  assert.deepEqual(
    fake.cdpCalls.find((c) => c.method === "Overlay.highlightRect")?.params,
    { x: 54, y: 14, width: 12, height: 12, color: { r: 10, g: 102, b: 194, a: 0.9 }, outlineColor: { r: 10, g: 102, b: 194, a: 0.9 } },
  );
  assert.ok(!methods(from).some((m) => ["DOM.scrollIntoViewIfNeeded", "DOM.getContentQuads", "Overlay.highlightNode"].includes(m)));
});

test("with show_actions off a point click, typing to the focus and a chord run in the background with focus emulation and leave the tab where it is", async () => {
  const desktop = await screenPage([SCREEN_SITE], SCREEN_PAGE, ["act.screenshots"], false);
  await screenshot(desktop);
  hitAt(GRID);
  stage.focused = GRID;
  for (const [id, action] of [
    ["p1", clickAt([60, 20])],
    ["p2", { type_focus: { text: "Jan" } }],
    ["p3", { press_chord: { key: "Ctrl+B", repeat: 1 } }],
  ] as const) {
    const report = await prepare(desktop, action, id);
    assert.equal(report.error, null, id);
    const from = fake.cdpCalls.length;
    const answer = await commit(desktop, report);
    assert.equal(answer["error"], null, `${id} ${JSON.stringify(answer)}`);
    const calls = fake.cdpCalls.slice(from);
    const emulation = calls.flatMap((c, at) => (c.method === "Emulation.setFocusEmulationEnabled" ? [{ at, params: c.params }] : []));
    const sent = calls.flatMap((c, at) => (c.method.startsWith("Input.dispatch") ? [at] : []));
    assert.deepEqual(emulation.at(0)?.params, { enabled: true }, id);
    assert.deepEqual(emulation.at(-1)?.params, { enabled: false }, id);
    assert.ok(sent.length > 0, id);
    assert.ok((emulation.at(0)?.at ?? Infinity) < Math.min(...sent) && Math.max(...sent) < (emulation.at(-1)?.at ?? -1), id);
    assert.ok(!calls.some((c) => c.method === "Page.bringToFront" || c.method.startsWith("Overlay.")), id);
  }
});

test("a Desktop that does not announce working from screenshots gets CAPTURE_FAILED for an outdated point and an action result without the frame origin", async () => {
  const desktop = await screenPage([SCREEN_SITE], SCREEN_PAGE, []);
  hitAt(GRID);
  assert.equal((await prepare(desktop, clickAt([60, 20]), "p0")).error, "CAPTURE_FAILED");
  await screenshot(desktop);
  const report = await prepare(desktop, clickAt([60, 20]), "p1");
  assert.equal(report.error, null);
  const done = await commit(desktop, report);
  assert.equal(done["error"], null);
  assert.ok(!("frame_origin" in (done["result"] as Record<string, unknown>)));
  assert.equal(status().state, "ready");
});

test("a point click whose node, view or page changed between prepare and commit sends no input", async () => {
  const desktop = await screenPage();
  await screenshot(desktop);
  hitAt(GRID);
  const moved = await prepare(desktop, clickAt([60, 20]), "p1");
  hitAt(23);
  assert.deepEqual(await commit(desktop, moved), { result: null, error: "TARGET_CHANGED" });
  await screenshot(desktop);
  hitAt(GRID);
  const scrolled = await prepare(desktop, clickAt([60, 20]), "p2");
  fake.cdp.set("Page.getLayoutMetrics", () => viewMetrics(0, 30));
  assert.deepEqual(await commit(desktop, scrolled), { result: null, error: "SCREENSHOT_OUTDATED" });
  assert.deepEqual(inputs(), []);
});

test("a point action committed without a prepare, with another digest or after the prepare expired sends no input event", async () => {
  const desktop = await screenPage();
  await screenshot(desktop);
  hitAt(GRID);
  assert.deepEqual(await result(desktop, desktop.commit("s1", "never", Buffer.alloc(32).toString("base64url"))), {
    result: null,
    error: "NOT_PREPARED",
  });
  const report = await prepare(desktop, clickAt([60, 20]));
  assert.deepEqual(await result(desktop, desktop.commit("s1", "p1", Buffer.alloc(32, 1).toString("base64url"))), {
    result: null,
    error: "NOT_PREPARED",
  });
  assert.deepEqual(await commit(desktop, report), { result: null, error: "NOT_PREPARED" });
  const late = await prepare(desktop, clickAt([60, 20]), "p2", 1_000);
  now += 1_001;
  assert.deepEqual(await commit(desktop, late), { result: null, error: "PREPARE_EXPIRED" });
  assert.deepEqual(inputs(), []);
});

test("a password field under the point or holding the focus is the person's step", async () => {
  const desktop = await screenPage([SCREEN_SITE], [["INPUT", { $id: 21, type: "password", "aria-label": "Password", $box: "10,10,20,10" }]]);
  await screenshot(desktop);
  hitAt(21);
  const under = await prepare(desktop, clickAt([15, 15]), "p1");
  assert.equal(under.report?.user_step, "password", JSON.stringify(under));
  stage.focused = 21;
  assert.equal((await prepare(desktop, { type_focus: { text: "x" } }, "p2")).report?.user_step, "password");
});

test("outside a site that works from screenshots only a password, code or card field stays the person's step; a pay button is NOT_ACTIONABLE", async () => {
  const desktop = await screenPage(
    ["https://docs.example.org"],
    [
      ["INPUT", { $id: 21, type: "password", "aria-label": "Password", $box: "10,10,20,10" }],
      ["BUTTON", { $id: 23, $box: "0,40,30,10" }, "Pay now"],
    ],
  );
  stage.ax[23] = { role: "button", name: "Pay now" };
  stage.focused = 21;
  assert.equal((await prepare(desktop, { type_focus: { text: "x" } }, "p1")).report?.user_step, "password");
  await screenshot(desktop);
  hitAt(23);
  assert.equal((await prepare(desktop, clickAt([10, 45]), "p2")).error, "NOT_ACTIONABLE");
  stage.focused = 23;
  assert.equal((await prepare(desktop, { press_chord: { key: "Shift+Enter", repeat: 1 } }, "p3")).error, "NOT_ACTIONABLE");
  assert.deepEqual(inputs(), []);
});

interface CrossFrame {
  session: string;
  owner: number;
  box: [number, number, number, number];
  url: string;
  body: DomNode[];
}

const quad = (l: number, t: number, w: number, h: number): number[] => [l, t, l + w, t, l + w, t + h, l, t + h];

function crossFrames(frames: CrossFrame[]): void {
  fake.frameTargets.set(
    7,
    frames.map((f) => ({ sessionId: f.session, targetId: `T-${f.session}`, type: "iframe", url: f.url, parent: null })),
  );
  for (const f of frames) {
    const child = domSnapshot({ url: f.url, frameId: `T-${f.session}`, body: f.body }) as { documents: Record<string, unknown>[] };
    Object.assign(child.documents[0] ?? {}, { scrollOffsetX: 0, scrollOffsetY: 0 });
    fake.sessionSnapshots.set(f.session, child);
  }
  fake.cdp.set("DOM.getFrameOwner", (call) => {
    const f = frames.find((c) => `T-${c.session}` === call.params["frameId"]);
    return call.sessionId === undefined && f !== undefined ? { backendNodeId: f.owner } : {};
  });
  fake.cdp.set("DOM.getBoxModel", (call) => {
    const [l, t, w, h] = frames.find((c) => c.owner === call.params["backendNodeId"])?.box ?? [0, 0, 0, 0];
    return { model: { border: quad(l, t, w, h), content: quad(l + 2, t + 2, w - 4, h - 4), width: w, height: h } };
  });
}

function hitIn(nodes: Record<string, number>): void {
  stage.hit = null;
  fake.cdp.set("DOM.getNodeForLocation", (call) => ({ backendNodeId: nodes[call.sessionId ?? "top"] ?? -1, frameId: "main" }));
}

const FRAME_SITE = "https://docs.example.org";
const SHEET_FRAME: CrossFrame = { session: "S1", owner: 50, box: [40, 10, 50, 30], url: `${FRAME_SITE}/sheet`, body: [["CANVAS", { $id: 7, $box: "0,0,46,26" }]] };

async function framedSheet(): Promise<FakeDesktop> {
  const desktop = await screenPage([FRAME_SITE], [["IFRAME", { $id: 50, $box: "40,10,50,30" }]]);
  crossFrames([SHEET_FRAME]);
  stage.ax[7] = { role: "generic", name: "Sheet" };
  return desktop;
}

function focusedAx(id: number, role = "generic"): Record<string, unknown> {
  return { backendDOMNodeId: id, role: { value: role }, properties: [{ name: "focused", value: { value: true } }] };
}

function focusInSheetFrame(main: number[], frame: number[]): void {
  fake.cdp.set("Accessibility.getFullAXTree", (call) => ({ nodes: (call.sessionId === "S1" ? frame : main).map((id) => focusedAx(id)) }));
}

test("typing without a ref takes the focus in a frame of another process when Chrome also marks the frame's owner as focused", async () => {
  const desktop = await framedSheet();
  focusInSheetFrame([50], [7]);
  const report = await prepare(desktop, { type_focus: { text: "Jan" } });
  assert.equal(report.error, null);
  assert.equal(report.report?.frame_origin, FRAME_SITE);
  assert.equal((await commit(desktop, report))["error"], null);
  assert.deepEqual(
    inputs().map((c) => `${String(c.params["type"])} ${String(c.params["key"])}`),
    ["keyDown J", "keyUp J", "keyDown a", "keyUp a", "keyDown n", "keyUp n"],
  );
  assert.ok(fake.cdpCalls.some((c) => c.method === "DOM.getFrameOwner" && c.sessionId === undefined && c.params["frameId"] === "T-S1"));
});

test("a focused frame owner counts as a focus when its frame holds none, and another focused element is never skipped", async () => {
  const desktop = await framedSheet();
  focusInSheetFrame([50], []);
  assert.equal((await prepare(desktop, { type_focus: { text: "Jan" } }, "p1")).error, "NOT_ACTIONABLE");
  focusInSheetFrame([51], [7]);
  assert.equal((await prepare(desktop, { type_focus: { text: "Jan" } }, "p2")).error, "NOT_ACTIONABLE");
  focusInSheetFrame([50, 51], [7]);
  assert.equal((await prepare(desktop, { type_focus: { text: "Jan" } }, "p3")).error, "NOT_ACTIONABLE");
  assert.deepEqual(inputs(), []);
});

async function srcdocEditor(): Promise<FakeDesktop> {
  const desktop = await actSession();
  const snapshot = domSnapshot(
    { url: PAGE_URL, body: [["IFRAME", { $id: 60 }]] },
    { url: "about:srcdoc", frameId: "F-src", body: [["LABEL", { for: "c" }, "Comment"], ["TEXTAREA", { id: "c", $id: 62 }]] },
  ) as { documents: { nodes: Record<string, unknown> }[] };
  const top = snapshot.documents[0];
  assert.ok(top !== undefined);
  top.nodes["contentDocumentIndex"] = { index: [3], value: [1] };
  fake.snapshots.set(7, snapshot);
  fake.frameTrees.set("7", { frameTree: { frame: { id: "main", loaderId: "L" }, childFrames: [{ frame: { id: "F-src", url: "about:srcdoc" } }] } });
  stage.ax = { 62: { role: "textbox", name: "Comment" } };
  fake.cdp.set("DOM.getFrameOwner", (call) => (call.sessionId === undefined && call.params["frameId"] === "F-src" ? { backendNodeId: 60 } : {}));
  return desktop;
}

function srcdocFocus(ownerMarked: boolean): void {
  fake.cdp.set("Accessibility.getFullAXTree", (call) => {
    const inFrame = call.params["frameId"] === "F-src";
    const nodes = call.sessionId !== undefined || stage.focused !== 62 ? [] : inFrame ? [focusedAx(58, "RootWebArea"), focusedAx(62, "textbox")] : ownerMarked ? [focusedAx(60, "Iframe")] : [];
    return { nodes };
  });
}

for (const ownerMarked of [true, false]) {
  test(`typing into a field of a same-process frame finds its focus in that frame's own accessibility tree, owner marked: ${String(ownerMarked)}`, async () => {
    const desktop = await srcdocEditor();
    srcdocFocus(ownerMarked);
    assert.match(await readPage(desktop), /\(#e1\)/);
    const report = await prepare(desktop, { type: { element: "e1", text: "x", replace: false } });
    assert.equal(report.error, null);
    assert.equal((await commit(desktop, report))["error"], null);
    assert.deepEqual(
      inputs().map((c) => c.method),
      ["Input.insertText"],
    );
    assert.ok(fake.cdpCalls.some((c) => c.method === "Accessibility.getFullAXTree" && c.params["frameId"] === "F-src"));
  });
}

test("a same-process frame whose accessibility tree cannot be read leaves the focus unknown, and frames of another process are not read twice", async () => {
  const desktop = await srcdocEditor();
  srcdocFocus(false);
  await readPage(desktop);
  fake.frameTrees.set("7", {
    frameTree: { frame: { id: "main", loaderId: "L" }, childFrames: [{ frame: { id: "F-src", url: "about:srcdoc" } }, { frame: { id: "T-S1", url: "https://docs.example.org/x" } }] },
  });
  fake.frameTargets.set(7, [{ sessionId: "S1", targetId: "T-S1", type: "iframe", url: "https://docs.example.org/x", parent: null }]);
  fake.sessionSnapshots.set("S1", domSnapshot({ url: "https://docs.example.org/x", frameId: "T-S1", body: [] }));
  const report = await prepare(desktop, { press_key: { key: "ArrowDown", element: null } });
  assert.equal(report.error, null);
  assert.deepEqual(
    fake.cdpCalls.filter((c) => c.method === "Accessibility.getFullAXTree" && c.params["frameId"] !== undefined).map((c) => [c.sessionId ?? null, c.params["frameId"]]),
    [[null, "F-src"]],
  );
  const tree = fake.cdp.get("Accessibility.getFullAXTree");
  fake.cdp.set("Accessibility.getFullAXTree", (call) => {
    if (call.params["frameId"] !== undefined) {
      throw new Error(JSON.stringify({ code: -32000, message: "Frame with the given frameId is not found." }));
    }
    return tree?.(call) ?? { nodes: [] };
  });
  assert.equal((await prepare(desktop, { press_key: { key: "ArrowDown", element: null } }, "p2")).error, "NOT_ACTIONABLE");
  assert.deepEqual(inputs(), []);
});

test("a tab with more same-process frames than the frame limit leaves the focus unknown after reading the limit", async () => {
  const desktop = await srcdocEditor();
  srcdocFocus(false);
  await readPage(desktop);
  const childFrames = Array.from({ length: MAX_FRAME_ORIGINS + 1 }, (_, i) => ({ frame: { id: `F${i}`, url: "about:blank" } }));
  fake.frameTrees.set("7", { frameTree: { frame: { id: "main", loaderId: "L" }, childFrames } });
  assert.equal((await prepare(desktop, { press_key: { key: "ArrowDown", element: null } })).error, "NOT_ACTIONABLE");
  assert.equal(fake.cdpCalls.filter((c) => c.method === "Accessibility.getFullAXTree" && c.params["frameId"] !== undefined).length, MAX_FRAME_ORIGINS);
});

test("a point over a frame of another process is resolved in the frame session through the owner's content box", async () => {
  const desktop = await framedSheet();
  fake.cdp.set("Page.getLayoutMetrics", (call) => viewMetrics(0, call.sessionId === undefined ? 0 : 100));
  hitIn({ top: 50, S1: 7 });
  await screenshot(desktop);
  const report = await prepare(desktop, clickAt([50, 20]));
  assert.equal(report.error, null);
  assert.equal(report.report?.frame_origin, FRAME_SITE);
  assert.deepEqual(
    fake.cdpCalls.filter((c) => c.method === "DOM.getNodeForLocation").map((c) => [c.sessionId ?? null, c.params["x"], c.params["y"]]),
    [
      [null, 50, 20],
      ["S1", 8, 108],
    ],
  );
  assert.equal((await commit(desktop, report))["error"], null);
  assert.deepEqual(
    inputs().map((c) => [c.sessionId ?? null, c.params["type"], c.params["x"], c.params["y"]]),
    [
      [null, "mouseMoved", 50, 20],
      [null, "mousePressed", 50, 20],
      [null, "mouseReleased", 50, 20],
    ],
  );
});

test("at a device pixel ratio of 2 a point over a frame of another process resolves in the frame session as at a ratio of 1", async () => {
  const desktop = await screenPage([FRAME_SITE], [["IFRAME", { $id: 50, $box: "80,20,100,60" }]]);
  crossFrames([{ ...SHEET_FRAME, body: [["CANVAS", { $id: 7, $box: "0,0,92,52" }]] }]);
  stage.ax[7] = { role: "generic", name: "Sheet" };
  fake.cdp.set("Page.getLayoutMetrics", (call) => viewMetrics(0, call.sessionId === undefined ? 0 : 100, 1, 2));
  hitIn({ top: 50, S1: 7 });
  await screenshot(desktop);
  const report = await prepare(desktop, clickAt([50, 20]));
  assert.equal(report.error, null);
  assert.equal(report.report?.frame_origin, FRAME_SITE);
  assert.deepEqual(
    fake.cdpCalls.filter((c) => c.method === "DOM.getNodeForLocation").map((c) => [c.sessionId ?? null, c.params["x"], c.params["y"]]),
    [
      [null, 50, 20],
      ["S1", 8, 108],
    ],
  );
  assert.equal((await commit(desktop, report))["error"], null);
});

function reattachingFrame(frame: CrossFrame): void {
  let epoch = 0;
  const snapshot = fake.sessionSnapshots.get(frame.session);
  fake.frameTargets.set(7, []);
  fake.cdp.set("Target.setAutoAttach", (call) => {
    if (call.sessionId === undefined && call.params["autoAttach"] === true) {
      fake.onEvent.fire({ tabId: 7 }, "Target.detachedFromTarget", { sessionId: `${frame.session}-${epoch}` });
      epoch += 1;
      const sessionId = `${frame.session}-${epoch}`;
      fake.sessionSnapshots.set(sessionId, snapshot);
      fake.onEvent.fire({ tabId: 7 }, "Target.attachedToTarget", {
        sessionId,
        targetInfo: { targetId: `T-${frame.session}`, type: "iframe", url: frame.url, title: "", attached: true },
        waitingForDebugger: false,
      });
    }
    return {};
  });
}

test("typing and a chord in a frame of another process hold their target although every focus check attaches the frame again under a new session", async () => {
  const desktop = await framedSheet();
  reattachingFrame(SHEET_FRAME);
  fake.cdp.set("Accessibility.getFullAXTree", (call) =>
    call.sessionId?.startsWith("S1-") === true
      ? { nodes: [{ backendDOMNodeId: 7, role: { value: "generic" }, properties: [{ name: "focused", value: { value: true } }] }] }
      : { nodes: [] },
  );
  const typed = await prepare(desktop, { type_focus: { text: "a\tb\nc" } }, "p1");
  assert.equal(typed.error, null);
  assert.equal(typed.report?.frame_origin, FRAME_SITE);
  const answer = await commit(desktop, typed);
  assert.equal(answer["error"], null, JSON.stringify(answer));
  const chord = await prepare(desktop, { press_chord: { key: "Tab", repeat: 2 } }, "p2");
  assert.equal((await commit(desktop, chord))["error"], null);
  assert.deepEqual(
    inputs()
      .filter((c) => c.params["type"] !== "keyUp")
      .map((c) => String(c.params["key"])),
    ["a", "Tab", "b", "Enter", "c", "Tab", "Tab"],
  );
});

test("a point over a frame owner that the screenshot did not show is SCREENSHOT_OUTDATED and sends no input", async () => {
  const desktop = await screenPage();
  for (const owner of ["IFRAME", "FRAME", "OBJECT", "EMBED", "FENCEDFRAME"]) {
    page(...SCREEN_PAGE);
    await screenshot(desktop);
    page(["CANVAS", { $id: GRID, $box: "40,10,50,30" }], [owner, { $id: 50, $box: "50,10,30,20" }]);
    hitAt(50);
    assert.equal((await prepare(desktop, clickAt([60, 20]), `p-${owner}`)).error, "SCREENSHOT_OUTDATED", owner);
    assert.deepEqual(inputs(), [], owner);
  }
});

test("a frame of another process laid after the screenshot over a frame it showed is SCREENSHOT_OUTDATED and sends no input", async () => {
  const desktop = await framedSheet();
  await screenshot(desktop);
  page(["IFRAME", { $id: 50, $box: "40,10,50,30" }], ["IFRAME", { $id: 60, $box: "40,10,50,30" }]);
  hitIn({ top: 60, S1: 7 });
  assert.equal((await prepare(desktop, clickAt([50, 20]))).error, "SCREENSHOT_OUTDATED");
  assert.deepEqual(
    fake.cdpCalls.filter((c) => c.method === "DOM.getNodeForLocation").map((c) => c.sessionId ?? null),
    [null],
  );
  assert.deepEqual(inputs(), []);
});

test("a point descends into the frame whose owner it hits, not into a larger frame of a flagged site under it", async () => {
  const panel: CrossFrame = { session: "S2", owner: 51, box: [50, 12, 30, 20], url: `${SCREEN_SITE}/panel`, body: [["BUTTON", { $id: 8, $box: "0,0,26,16" }, "Pay"]] };
  const corner: CrossFrame = { session: "S3", owner: 52, box: [55, 12, 12, 12], url: `${FRAME_SITE}/corner`, body: [["CANVAS", { $id: 9, $box: "0,0,8,8" }]] };
  const desktop = await screenPage(
    [FRAME_SITE],
    [
      ["IFRAME", { $id: 50, $box: "40,10,50,30" }],
      ["IFRAME", { $id: 52, $box: "55,12,12,12" }],
      ["IFRAME", { $id: 51, $box: "50,12,30,20" }],
    ],
  );
  crossFrames([SHEET_FRAME, panel, corner]);
  stage.ax[7] = { role: "generic", name: "Sheet" };
  stage.ax[8] = { role: "button", name: "Pay" };
  await screenshot(desktop);
  hitIn({ top: 51, S1: 7, S2: 8, S3: 9 });
  assert.equal((await prepare(desktop, clickAt([60, 20]))).error, "NOT_ACTIONABLE");
  assert.deepEqual(
    fake.cdpCalls.filter((c) => c.method === "DOM.getNodeForLocation").map((c) => c.sessionId ?? null),
    [null, "S2"],
  );
  assert.deepEqual(inputs(), []);
});

test("a point on a frame owner the screenshot showed, outside the content of a frame it placed, is NOT_ACTIONABLE and sends no input", async () => {
  const desktop = await framedSheet();
  await screenshot(desktop);
  hitIn({ top: 50, S1: 7 });
  assert.equal((await prepare(desktop, clickAt([40, 20]), "p-border")).error, "NOT_ACTIONABLE");
  for (const owner of ["IFRAME", "FRAME", "OBJECT", "EMBED", "FENCEDFRAME"]) {
    page(...SCREEN_PAGE, [owner, { $id: 60, $box: "0,25,30,10" }]);
    await screenshot(desktop);
    hitIn({ top: 60 });
    assert.equal((await prepare(desktop, clickAt([10, 30]), `p-${owner}`)).error, "NOT_ACTIONABLE", owner);
  }
  assert.deepEqual(inputs(), []);
});

test("a point over a frame whose owner moved in the page since the screenshot is SCREENSHOT_OUTDATED at the prepare and at the commit and sends no input", async () => {
  const desktop = await framedSheet();
  hitIn({ top: 50, S1: 7 });
  await screenshot(desktop);
  const shifted: CrossFrame = { ...SHEET_FRAME, box: [40, 14, 50, 30] };
  crossFrames([shifted]);
  assert.equal((await prepare(desktop, clickAt([50, 20]), "p1")).error, "SCREENSHOT_OUTDATED");
  assert.deepEqual(
    fake.cdpCalls.filter((c) => c.method === "DOM.getNodeForLocation").map((c) => c.sessionId ?? null),
    [null],
  );
  crossFrames([SHEET_FRAME]);
  const report = await prepare(desktop, clickAt([50, 20]), "p2");
  assert.equal(report.error, null);
  crossFrames([shifted]);
  assert.deepEqual(await commit(desktop, report), { result: null, error: "SCREENSHOT_OUTDATED" });
  crossFrames([SHEET_FRAME]);
  await screenshot(desktop);
  fake.cdpErrors.set("7:DOM.getBoxModel", { code: -32000, message: "Could not compute box model." });
  assert.equal((await prepare(desktop, clickAt([50, 20]), "p3")).error, "SCREENSHOT_OUTDATED");
  assert.deepEqual(inputs(), []);
});

test("a point descends through a frame of another process into a frame that frame holds, matching each owner in its own session", async () => {
  const cell = `${FRAME_SITE}/cell`;
  const desktop = await screenPage(
    [FRAME_SITE],
    [
      ["IFRAME", { $id: 40, $box: "40,10,50,30" }],
      ["EMBED", { $id: 50, $box: "0,0,20,8" }],
    ],
  );
  fake.frameTargets.set(7, [
    { sessionId: "S1", targetId: "T-S1", type: "iframe", url: SHEET_FRAME.url, parent: null },
    { sessionId: "S2", targetId: "T-S2", type: "iframe", url: cell, parent: "S1" },
  ]);
  for (const [session, url, body] of [
    ["S1", SHEET_FRAME.url, [["IFRAME", { $id: 50, $box: "4,4,30,16" }]]],
    ["S2", cell, [["CANVAS", { $id: 9, $box: "0,0,26,12" }]]],
  ] as const) {
    const snapshot = domSnapshot({ url, frameId: `T-${session}`, body: [...body] as DomNode[] }) as { documents: Record<string, unknown>[] };
    Object.assign(snapshot.documents[0] ?? {}, { scrollOffsetX: 0, scrollOffsetY: 0 });
    fake.sessionSnapshots.set(session, snapshot);
  }
  const owners: Record<string, [string, number, [number, number, number, number]]> = {
    "T-S1": ["top", 40, [40, 10, 50, 30]],
    "T-S2": ["S1", 50, [4, 4, 30, 16]],
  };
  fake.cdp.set("DOM.getFrameOwner", (call) => {
    const owner = owners[String(call.params["frameId"])];
    return owner !== undefined && owner[0] === (call.sessionId ?? "top") ? { backendNodeId: owner[1] } : {};
  });
  fake.cdp.set("DOM.getBoxModel", (call) => {
    const owner = Object.values(owners).find(([session, node]) => session === (call.sessionId ?? "top") && node === call.params["backendNodeId"]);
    const [l, t, w, h] = owner?.[2] ?? [0, 0, 0, 0];
    return { model: { border: quad(l, t, w, h), content: quad(l + 2, t + 2, w - 4, h - 4), width: w, height: h } };
  });
  stage.ax[9] = { role: "generic", name: "Cell" };
  await screenshot(desktop);
  hitIn({ top: 40, S1: 50, S2: 9 });
  const report = await prepare(desktop, clickAt([50, 20]), "p1");
  assert.equal(report.error, null);
  assert.equal(report.report?.frame_origin, FRAME_SITE);
  assert.deepEqual(
    fake.cdpCalls.filter((c) => c.method === "DOM.getNodeForLocation").map((c) => [c.sessionId ?? null, c.params["x"], c.params["y"]]),
    [
      [null, 50, 20],
      ["S1", 8, 8],
      ["S2", 2, 2],
    ],
  );
  const from = fake.cdpCalls.length;
  hitIn({ top: 50, S1: 50, S2: 9 });
  assert.equal((await prepare(desktop, clickAt([50, 20]), "p2")).error, "NOT_ACTIONABLE");
  assert.deepEqual(
    fake.cdpCalls.slice(from).filter((c) => c.method === "DOM.getNodeForLocation").map((c) => c.sessionId ?? null),
    [null],
  );
  assert.deepEqual(inputs(), []);
});

test("a point on the owner of a frame of the same process does not descend into it and is NOT_ACTIONABLE", async () => {
  const desktop = await screenPage([SCREEN_SITE], [["IFRAME", { $id: 60, $box: "40,10,50,30" }]]);
  const snapshot = domSnapshot(
    { url: PAGE_URL, body: [["IFRAME", { $id: 60, $box: "40,10,50,30" }]] },
    { url: `${SCREEN_SITE}/inner`, frameId: "F2", body: [["CANVAS", { $id: 61, $box: "42,12,46,26" }]] },
  ) as { documents: Record<string, unknown>[] };
  Object.assign(snapshot.documents[1] ?? {}, { scrollOffsetX: 0, scrollOffsetY: 0 });
  fake.snapshots.set(7, snapshot);
  fake.cdp.set("DOM.getFrameOwner", (call) => (call.sessionId === undefined && call.params["frameId"] === "F2" ? { backendNodeId: 60 } : {}));
  fake.cdp.set("DOM.getBoxModel", () => ({ model: { border: quad(40, 10, 50, 30), content: quad(42, 12, 46, 26), width: 50, height: 30 } }));
  await screenshot(desktop);
  hitIn({ top: 60 });
  assert.equal((await prepare(desktop, clickAt([50, 20]))).error, "NOT_ACTIONABLE");
  assert.deepEqual(
    fake.cdpCalls.filter((c) => c.method === "DOM.getNodeForLocation").map((c) => c.sessionId ?? null),
    [null],
  );
  assert.deepEqual(inputs(), []);
});

test("a point over a frame whose session is gone since the screenshot is SCREENSHOT_OUTDATED and sends no input", async () => {
  const desktop = await framedSheet();
  await screenshot(desktop);
  fake.onEvent.fire({ tabId: 7 }, "Target.detachedFromTarget", { sessionId: "S1" });
  hitIn({ top: 50, S1: 7 });
  assert.equal((await prepare(desktop, clickAt([50, 20]))).error, "SCREENSHOT_OUTDATED");
  assert.deepEqual(
    fake.cdpCalls.filter((c) => c.method === "DOM.getNodeForLocation").map((c) => c.sessionId ?? null),
    [null],
  );
  assert.deepEqual(inputs(), []);
});

function keyLog(): unknown[] {
  return fake.cdpCalls
    .filter((c) => ["Input.dispatchKeyEvent", "Accessibility.getFullAXTree", "Page.getFrameTree"].includes(c.method))
    .map((c) => (c.method === "Input.dispatchKeyEvent" ? `${String(c.params["type"])} ${String(c.params["key"])}` : c.method));
}

test("typing without a ref needs exactly one focused node, in a document of a site that works from screenshots", async () => {
  const desktop = await screenPage();
  assert.equal((await prepare(desktop, { type_focus: { text: "Jan" } }, "p1")).error, "NOT_ACTIONABLE");
  stage.focused = GRID;
  assert.equal((await prepare(desktop, { type_focus: { text: "Jan" } }, "p2")).error, null);
  await flagSites(desktop, ["https://docs.example.org"]);
  assert.equal((await prepare(desktop, { type_focus: { text: "Jan" } }, "p3")).error, "NOT_ACTIONABLE");
  assert.deepEqual(inputs(), []);
});

test("typing without a ref sends key events, a line break as Enter and a tab as Tab, and checks the focus at the start, after each Enter and Tab and at the end", async () => {
  const desktop = await screenPage();
  stage.focused = GRID;
  const report = await prepare(desktop, { type_focus: { text: "ab\tc\nd" } });
  const from = keyLog().length;
  const answer = await commit(desktop, report);
  assert.equal(answer["error"], null, JSON.stringify(answer));
  assert.deepEqual((answer["result"] as Record<string, unknown>)["target"], { role: "generic", name: "Grid" });
  const log = keyLog().slice(from);
  const tree = "Page.getFrameTree";
  const focus = "Accessibility.getFullAXTree";
  assert.deepEqual(log, [
    focus,
    tree,
    tree,
    focus,
    tree,
    tree,
    "keyDown a",
    "keyUp a",
    tree,
    "keyDown b",
    "keyUp b",
    tree,
    "rawKeyDown Tab",
    "keyUp Tab",
    focus,
    tree,
    tree,
    "keyDown c",
    "keyUp c",
    tree,
    "keyDown Enter",
    "keyUp Enter",
    focus,
    tree,
    tree,
    "keyDown d",
    "keyUp d",
    focus,
    tree,
  ]);
  const enter = inputs().find((c) => c.params["key"] === "Enter")?.params;
  assert.deepEqual(enter, { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r", unmodifiedText: "\r" });
});

test("a focus that moves to another node during typing stops it at the next Enter or Tab", async () => {
  const desktop = await screenPage();
  stage.focused = GRID;
  fake.cdp.set("Input.dispatchKeyEvent", (call) => {
    if (call.params["type"] === "keyUp" && call.params["key"] === "Tab") {
      stage.focused = 21;
    }
    return {};
  });
  const report = await prepare(desktop, { type_focus: { text: "ab\tcd" } });
  assert.deepEqual(await commit(desktop, report), { result: null, error: "INPUT_UNCONFIRMED" });
  assert.deepEqual(
    inputs().map((c) => `${String(c.params["type"])} ${String(c.params["key"])}`),
    ["keyDown a", "keyUp a", "keyDown b", "keyUp b", "rawKeyDown Tab", "keyUp Tab"],
  );
});

test("typing stops before the next character when the tab shows another page", async () => {
  const desktop = await screenPage();
  stage.focused = GRID;
  fake.cdp.set("Input.dispatchKeyEvent", (call) => {
    if (call.params["type"] === "keyUp") {
      fake.frameTrees.set("7", { frameTree: { frame: { id: "main", loaderId: "L2" } } });
    }
    return {};
  });
  const report = await prepare(desktop, { type_focus: { text: "abc" } });
  assert.deepEqual(await commit(desktop, report), { result: null, error: "INPUT_UNCONFIRMED" });
  assert.deepEqual(inputs().length, 2);
});

test("a chord goes to the focused node as one key with its modifiers as often as repeat says, Ctrl as Command on a Mac", async () => {
  const desktop = await screenPage();
  assert.equal((await prepare(desktop, { press_chord: { key: "Ctrl+B", repeat: 1 } }, "p0")).error, "NOT_ACTIONABLE");
  stage.focused = GRID;
  const report = await prepare(desktop, { press_chord: { key: "Ctrl+B", repeat: 3 } });
  assert.equal((await commit(desktop, report))["error"], null);
  const bold = { key: "b", code: "KeyB", windowsVirtualKeyCode: 66, modifiers: 2 };
  assert.deepEqual(
    inputs().map((c) => c.params),
    [1, 2, 3].flatMap(() => [
      { type: "rawKeyDown", ...bold },
      { type: "keyUp", ...bold },
    ]),
  );
  const before = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  Object.defineProperty(globalThis, "navigator", { value: { userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)" }, configurable: true });
  try {
    const mac = await prepare(desktop, { press_chord: { key: "Ctrl+Shift+ArrowDown", repeat: 1 } }, "p2"); // gitleaks:allow
    assert.equal((await commit(desktop, mac))["error"], null);
  } finally {
    if (before !== undefined) {
      Object.defineProperty(globalThis, "navigator", before);
    }
  }
  assert.deepEqual(inputs().at(-1)?.params, { type: "keyUp", key: "ArrowDown", code: "ArrowDown", windowsVirtualKeyCode: 40, modifiers: 12 });
});

test("a repeated chord stops with no further key when the focus leaves the documents of sites that work from screenshots", async () => {
  const frameSite = "https://docs.example.org";
  const desktop = await screenPage([frameSite], [["IFRAME", { $id: 50, $box: "40,10,50,30" }], ...SCREEN_PAGE]);
  fake.frameTargets.set(7, [{ sessionId: "S1", targetId: "T-S1", type: "iframe", url: `${frameSite}/sheet`, parent: null }]);
  fake.sessionSnapshots.set("S1", domSnapshot({ url: `${frameSite}/sheet`, frameId: "T-S1", body: [["CANVAS", { $id: 7 }]] }));
  stage.ax[7] = { role: "generic", name: "Sheet" };
  let focus: { session: string | undefined; node: number } = { session: "S1", node: 7 };
  fake.cdp.set("Accessibility.getFullAXTree", (call) =>
    call.sessionId === focus.session
      ? { nodes: [{ backendDOMNodeId: focus.node, role: { value: "generic" }, properties: [{ name: "focused", value: { value: true } }] }] }
      : { nodes: [] },
  );
  let tabs = 0;
  fake.cdp.set("Input.dispatchKeyEvent", (call) => {
    if (call.params["type"] === "keyUp" && ++tabs === 2) {
      focus = { session: undefined, node: 23 };
    }
    return {};
  });
  const report = await prepare(desktop, { press_chord: { key: "Tab", repeat: 5 } });
  assert.equal(report.error, null);
  assert.deepEqual(await commit(desktop, report), { result: null, error: "INPUT_UNCONFIRMED" });
  assert.deepEqual(
    inputs().map((c) => `${String(c.params["type"])} ${String(c.params["key"])}`),
    ["rawKeyDown Tab", "keyUp Tab", "rawKeyDown Tab", "keyUp Tab"],
  );
});

test("a chord series follows the focus to another node of a document of a site that works from screenshots and checks it at the end", async () => {
  const desktop = await screenPage();
  stage.focused = GRID;
  fake.cdp.set("Input.dispatchKeyEvent", (call) => {
    if (call.params["type"] === "keyUp") {
      stage.focused = stage.focused === GRID ? 21 : GRID;
    }
    return {};
  });
  const report = await prepare(desktop, { press_chord: { key: "Tab", repeat: 2 } });
  const from = keyLog().length;
  assert.equal((await commit(desktop, report))["error"], null);
  const focus = "Accessibility.getFullAXTree";
  assert.deepEqual(
    keyLog()
      .slice(from)
      .filter((entry) => entry !== "Page.getFrameTree"),
    [focus, focus, "rawKeyDown Tab", "keyUp Tab", focus, "rawKeyDown Tab", "keyUp Tab", focus],
  );
});

const OWNER = 50;
const INNER = 60;

function pageWithChildFrame(childUrl: string): void {
  const snapshot = domSnapshot(
    { url: PAGE_URL, body: [["IFRAME", { $id: OWNER, $box: "0,0,10,10" }], ...SCREEN_PAGE] },
    { url: childUrl, frameId: "F1", body: [["DIV", { $id: INNER }]] },
  ) as { documents: { nodes: Record<string, unknown> }[] };
  const main = snapshot.documents[0];
  assert.ok(main !== undefined);
  main.nodes["contentDocumentIndex"] = { index: [3], value: [1] };
  fake.snapshots.set(7, snapshot);
}

function moveFocusAfterFirstKey(node: number): void {
  let sent = 0;
  fake.cdp.set("Input.dispatchKeyEvent", (call) => {
    if (call.params["type"] === "keyUp" && ++sent === 1) {
      stage.focused = node;
    }
    return {};
  });
}

for (const url of ["about:srcdoc", "about:blank"]) {
  test(`a Tab that moves the focus into an ${url} child document stops the chord series, whatever origin the document inherits`, async () => {
    const desktop = await screenPage();
    pageWithChildFrame(url);
    stage.focused = GRID;
    moveFocusAfterFirstKey(INNER);
    const report = await prepare(desktop, { press_chord: { key: "Tab", repeat: 3 } });
    assert.equal(report.error, null);
    assert.deepEqual(await commit(desktop, report), { result: null, error: "INPUT_UNCONFIRMED" });
    assert.deepEqual(
      inputs().map((c) => `${String(c.params["type"])} ${String(c.params["key"])}`),
      ["rawKeyDown Tab", "keyUp Tab"],
    );
  });
}

test("typing without a ref into an about:srcdoc document is NOT_ACTIONABLE", async () => {
  const desktop = await screenPage();
  pageWithChildFrame("about:srcdoc");
  stage.focused = INNER;
  assert.equal((await prepare(desktop, { type_focus: { text: "Jan" } })).error, "NOT_ACTIONABLE");
});

test("a frame element holding the focus is no target: typing without a ref is NOT_ACTIONABLE and a chord series stops when the focus moves there", async () => {
  const desktop = await screenPage();
  pageWithChildFrame(`${SCREEN_SITE}/inner`);
  stage.focused = OWNER;
  assert.equal((await prepare(desktop, { type_focus: { text: "Jan" } }, "p0")).error, "NOT_ACTIONABLE");
  stage.focused = GRID;
  moveFocusAfterFirstKey(OWNER);
  const report = await prepare(desktop, { press_chord: { key: "Tab", repeat: 3 } });
  assert.equal(report.error, null);
  assert.deepEqual(await commit(desktop, report), { result: null, error: "INPUT_UNCONFIRMED" });
  assert.equal(inputs().length, 2);
});

test("a chord series attaches new frames before each read of the focus", async () => {
  const desktop = await screenPage();
  stage.focused = GRID;
  const report = await prepare(desktop, { press_chord: { key: "Shift+ArrowDown", repeat: 2 } }); // gitleaks:allow
  const from = fake.cdpCalls.length;
  assert.equal((await commit(desktop, report))["error"], null);
  const log = fake.cdpCalls
    .slice(from)
    .filter((c) => ["Target.setAutoAttach", "Accessibility.getFullAXTree", "Input.dispatchKeyEvent"].includes(c.method))
    .map((c) => (c.method === "Target.setAutoAttach" ? `attach ${String(c.params["autoAttach"])}` : c.method))
    .filter((entry, i, all) => entry !== all[i - 1] || entry === "Accessibility.getFullAXTree");
  const series = log.slice(log.indexOf("Input.dispatchKeyEvent") - 3);
  assert.deepEqual(series, [
    "attach false",
    "attach true",
    "Accessibility.getFullAXTree",
    "Input.dispatchKeyEvent",
    "attach false",
    "attach true",
    "Accessibility.getFullAXTree",
    "Input.dispatchKeyEvent",
    "attach false",
    "attach true",
    "Accessibility.getFullAXTree",
  ]);
});

test("a chord series whose focus stays on one node reads that node's document once", async () => {
  const desktop = await screenPage();
  stage.focused = GRID;
  const report = await prepare(desktop, { press_chord: { key: "Shift+ArrowDown", repeat: 5 } }); // gitleaks:allow
  const from = fake.cdpCalls.length;
  assert.equal((await commit(desktop, report))["error"], null);
  const calls = fake.cdpCalls.slice(from);
  const firstKey = calls.findIndex((c) => c.method === "Input.dispatchKeyEvent");
  const snapshots = calls.slice(firstKey).filter((c) => c.method === "DOMSnapshot.captureSnapshot");
  assert.equal(snapshots.length, 0);
});

for (const [name, action] of [
  ["a chord series", { press_chord: { key: "Shift+ArrowDown", repeat: 4 } }], // gitleaks:allow
  ["typing without a ref", { type_focus: { text: "abcd" } }],
] as const) {
  test(`${name} stops before the next key when the site's flag is removed while it runs`, async () => {
    const desktop = await screenPage();
    stage.focused = GRID;
    let sent = 0;
    fake.cdp.set("Input.dispatchKeyEvent", (call) => {
      if (call.params["type"] === "keyUp" && ++sent === 1) {
        fake.session.data.set("session", { ...session(), screenshotSites: [] });
      }
      return {};
    });
    const report = await prepare(desktop, action);
    assert.equal(report.error, null);
    assert.deepEqual(await commit(desktop, report), { result: null, error: "INPUT_UNCONFIRMED" });
    assert.equal(inputs().length, 2);
  });
}

test("scroll with a coordinate turns the wheel at that point of the last screenshot and drops it", async () => {
  const desktop = await screenPage();
  const wheel = (coordinate: [number, number]): Promise<Record<string, unknown>> =>
    result(desktop, desktop.call("s1", "scroll", "t1", null, { direction: "down", coordinate }));
  assert.deepEqual(await wheel([60, 20]), { result: null, error: "SCREENSHOT_OUTDATED" });
  await screenshot(desktop);
  assert.deepEqual(await wheel([15, 15]), { result: null, error: "NOT_ACTIONABLE" });
  await screenshot(desktop);
  assert.deepEqual(await wheel([60, 20]), { result: { tab: "t1", origin: SCREEN_SITE }, error: null });
  assert.deepEqual(fake.cdpCalls.filter((c) => c.method === "Input.dispatchMouseEvent").map((c) => c.params), [
    { type: "mouseWheel", x: 60, y: 20, deltaX: 0, deltaY: 40 },
  ]);
  assert.deepEqual(await wheel([60, 20]), { result: null, error: "SCREENSHOT_OUTDATED" });
});

test("scroll with a coordinate in a session without a site that works from screenshots is ACTION_BLOCKED_BY_POLICY", async () => {
  const desktop = await savePage();
  fake.cdp.set("Page.getLayoutMetrics", () => viewMetrics());
  assert.deepEqual(await result(desktop, desktop.call("s1", "scroll", "t1", null, { direction: "down", coordinate: [10, 10] })), {
    result: null,
    error: "ACTION_BLOCKED_BY_POLICY",
  });
  assert.equal(fake.cdpCalls.filter((c) => c.method === "Input.dispatchMouseEvent").length, 0);
});

test("a point action's consent window offers the task answer Desktop allows, shows the point and the node under it, and its answer goes to Desktop", async () => {
  const desktop = await screenPage();
  await screenshot(desktop);
  hitAt(GRID);
  const report = await prepare(desktop, clickAt([60, 20]));
  askConsent(desktop, report);
  await waitFor(() => actState().requests.length === 1);
  const [shown] = actState().requests;
  assert.equal(shown?.taskAllowed, true);
  assert.deepEqual(shown?.view.action, clickAt([60, 20]));
  assert.equal(shown?.view.name, "Grid");
  assert.equal(shown?.view.frameOrigin, SCREEN_SITE);
  const digest = report.report?.action_digest ?? "";
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "answer", consentId: "k1", digest, answer: "once" }), { ok: true, detail: "once" });
  await waitFor(() => desktop.answers.length === 1);
  assert.deepEqual(desktop.answers, [{ session: "s1", consent_id: "k1", action_digest: digest, answer: "once" }]);
  assert.equal((await commit(desktop, report))["error"], null);
});

function wideMetrics(pageY = 0): unknown {
  const viewport = { pageX: 0, pageY, clientWidth: 400, clientHeight: 300 };
  return { layoutViewport: viewport, cssLayoutViewport: viewport, cssVisualViewport: { ...viewport, offsetX: 0, offsetY: 0, scale: 1, zoom: 1 } };
}

async function wideScreenPage(): Promise<FakeDesktop> {
  const desktop = await screenPage();
  canvas.width = 800;
  canvas.height = 600;
  fake.cdp.set("Page.getLayoutMetrics", () => wideMetrics());
  await screenshot(desktop);
  hitAt(GRID);
  return desktop;
}

function captures(): number {
  return fake.cdpCalls.filter((c) => c.method === "Page.captureScreenshot").length;
}

test("a point action's consent window carries a fresh masked crop around the point, enlarged 2.5 times, with the dot where the click lands", async () => {
  const desktop = await wideScreenPage();
  const report = await prepare(desktop, clickAt([600, 40]));
  const before = captures();
  canvas.events.length = 0;
  askConsent(desktop, report);
  await waitFor(() => actState().requests.length === 1);
  assert.equal(captures(), before + 1);
  assert.deepEqual(actState().requests[0]?.crop, { image: base64urlEncode(FAKE_JPEG), width: 320, height: 200, dot: { x: 160, y: 50 } });
  assert.deepEqual(canvas.encoded.at(-1), { from: { x: 472, y: 0, width: 256, height: 160 }, to: { width: 320, height: 200 } });
  assert.deepEqual(canvas.events, ["decode", "paint", "encode"]);
  assert.ok((canvas.painted.at(-1) ?? []).some((rect) => rect.x <= 20 && rect.y <= 20), "the input stays painted");
});

test("the crop of a point action on a tab behind another is taken under focus emulation without bringing the tab to the front", async () => {
  const desktop = await wideScreenPage();
  const report = await prepare(desktop, clickAt([600, 40]));
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.active = false;
  fake.cdp.set("Emulation.setFocusEmulationEnabled", () => ({}));
  const from = fake.cdpCalls.length;
  askConsent(desktop, report);
  await waitFor(() => actState().requests.length === 1);
  assert.deepEqual(actState().requests[0]?.crop, { image: base64urlEncode(FAKE_JPEG), width: 320, height: 200, dot: { x: 160, y: 50 } });
  const calls = fake.cdpCalls.slice(from).flatMap((c) => (c.method === "Emulation.setFocusEmulationEnabled" ? [`emulation ${String(c.params["enabled"])}`] : c.method === "Page.captureScreenshot" || c.method === "Page.bringToFront" ? [c.method] : []));
  assert.deepEqual(calls, ["emulation true", "Page.captureScreenshot", "emulation false"]);
  assert.equal(tab.active, false);
});

test("a crop near the edge of the view stays inside it and moves the dot instead", async () => {
  const desktop = await wideScreenPage();
  const report = await prepare(desktop, clickAt([790, 590]));
  askConsent(desktop, report);
  await waitFor(() => actState().requests.length === 1);
  assert.deepEqual(actState().requests[0]?.crop, { image: base64urlEncode(FAKE_JPEG), width: 320, height: 200, dot: { x: 307.5, y: 187.5 } });
  assert.deepEqual(canvas.encoded.at(-1)?.from, { x: 544, y: 440, width: 256, height: 160 });
});

test("a view that changed since the screenshot gives no crop and the window takes only Deny", async () => {
  const desktop = await wideScreenPage();
  const report = await prepare(desktop, clickAt([600, 40]));
  fake.cdp.set("Page.getLayoutMetrics", () => wideMetrics(30));
  const encoded = canvas.encoded.length;
  askConsent(desktop, report);
  await waitFor(() => actState().requests.length === 1);
  assert.deepEqual(actState().requests[0]?.crop, { error: "SCREENSHOT_OUTDATED" });
  assert.equal(canvas.encoded.length, encoded);
  const digest = report.report?.action_digest ?? "";
  for (const answer of ["once", "task"] as const) {
    await assert.rejects(controller.handlePanelRequest({ cmd: "answer", consentId: "k1", digest, answer }), /cannot show the marked place/);
  }
  assert.deepEqual(desktop.answers, []);
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "answer", consentId: "k1", digest, answer: "deny" }), { ok: true, detail: "deny" });
});

test("typing to the focus and a chord ask without a crop and take no screenshot for the window", async () => {
  const desktop = await screenPage();
  stage.focused = GRID;
  const before = captures();
  const typed = await prepare(desktop, { type_focus: { text: "Jan\tKowalski" } }, "p1");
  const chord = await prepare(desktop, { press_chord: { key: "Ctrl+B", repeat: 3 } }, "p2");
  askConsent(desktop, typed, "k1");
  askConsent(desktop, chord, "k2");
  await waitFor(() => actState().requests.length === 2);
  assert.deepEqual(
    actState().requests.map((r) => r.crop),
    [null, null],
  );
  assert.equal(captures(), before);
});

const SHEET_PAGE: DomNode[] = [["CANVAS", { $id: 22, $box: "0,0,100,30" }]];

async function sheetPage(capabilities = ["act.screenshots"]): Promise<FakeDesktop> {
  const desktop = await actSession({ capabilities });
  page(...SHEET_PAGE);
  fake.cdp.set("Page.getLayoutMetrics", () => viewMetrics());
  fake.cdp.set("Page.captureScreenshot", () => ({ data: Buffer.from("PNG").toString("base64") }));
  return desktop;
}

function screenshotRequests(desktop: FakeDesktop): unknown[] {
  return desktop.events.filter((e) => e["kind"] === "screenshots.request");
}

test("a screenshot that paints a large canvas offers working from screenshots on its site, and nothing goes to Desktop before a click", async () => {
  const desktop = await sheetPage();
  await screenshot(desktop);
  await waitFor(() => actState().offers.length === 1);
  assert.deepEqual(actState().offers, [{ session: "s1", tab: "t1", origin: SCREEN_SITE, tabOrigin: SCREEN_SITE }]);
  await settle();
  assert.deepEqual(screenshotRequests(desktop), []);
});

test("Set up in Speedwave sends one screenshots.request with the extension's origin, and the site is not offered again in the session", async () => {
  const desktop = await sheetPage();
  await screenshot(desktop);
  await waitFor(() => actState().offers.length === 1);
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "screenshots", origin: SCREEN_SITE, setUp: true }), { ok: true, detail: "sent" });
  await waitFor(() => screenshotRequests(desktop).length === 1);
  assert.deepEqual(screenshotRequests(desktop), [{ kind: "screenshots.request", tab: null, origin: SCREEN_SITE, title: null, blocker: null }]);
  assert.deepEqual(actState().offers, []);
  await assert.rejects(controller.handlePanelRequest({ cmd: "screenshots", origin: SCREEN_SITE, setUp: true }), /no longer waiting/);
  await screenshot(desktop);
  await settle();
  assert.deepEqual(actState().offers, []);
  assert.equal(screenshotRequests(desktop).length, 1);
});

test("Not now sends nothing and the site is not offered again in the session", async () => {
  const desktop = await sheetPage();
  await screenshot(desktop);
  await waitFor(() => actState().offers.length === 1);
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "screenshots", origin: SCREEN_SITE, setUp: false }), { ok: true, detail: "dismissed" });
  assert.deepEqual(actState().offers, []);
  await screenshot(desktop);
  await settle();
  assert.deepEqual(actState().offers, []);
  assert.deepEqual(screenshotRequests(desktop), []);
});

test("a site the panel did not offer cannot be sent, whatever origin the panel names", async () => {
  const desktop = await sheetPage();
  await assert.rejects(controller.handlePanelRequest({ cmd: "screenshots", origin: "https://evil.example", setUp: true }), /no longer waiting/);
  await settle();
  assert.deepEqual(screenshotRequests(desktop), []);
});

test("no offer for a Desktop that does not take screenshots.request, nor for a site that already works from screenshots", async () => {
  const older = await sheetPage([]);
  await screenshot(older);
  await settle();
  assert.deepEqual(actState().offers, []);
  await flagSites(older, [SCREEN_SITE]);
  await screenshot(older);
  await settle();
  assert.deepEqual(actState().offers, []);
});

test("the link drops a screenshots.request for a Desktop that does not take it and sends the events after it", async () => {
  for (const capabilities of [[], ["act.screenshots"]]) {
    const desktop = await sheetPage(capabilities);
    const link = controller.link;
    assert.ok(link !== null);
    await link.sendEvent("s1", { kind: "screenshots.request", tab: null, origin: SCREEN_SITE, title: null, blocker: null });
    await link.sendEvent("s1", { kind: "site.denied", tab: null, origin: SCREEN_SITE, title: null, blocker: null });
    await waitFor(() => desktop.events.some((e) => e["kind"] === "site.denied"));
    assert.equal(screenshotRequests(desktop).length, capabilities.length, capabilities.join());
    await link.close();
  }
});

test("View only offers nothing, Browse does, and an offer is not sent once the level is View only", async () => {
  const desktop = await sheetPage();
  desktop.policy("s1", { level: "view", sites: SITES });
  await waitFor(() => session()?.level === "view");
  await screenshot(desktop);
  await settle();
  assert.deepEqual(actState().offers, []);
  desktop.policy("s1", { level: "browse", sites: SITES });
  await waitFor(() => session()?.level === "browse");
  await screenshot(desktop);
  await waitFor(() => actState().offers.length === 1);
  desktop.policy("s1", { level: "view", sites: SITES });
  await waitFor(() => session()?.level === "view");
  await assert.rejects(controller.handlePanelRequest({ cmd: "screenshots", origin: SCREEN_SITE, setUp: true }), /View only/);
  await settle();
  assert.deepEqual(screenshotRequests(desktop), []);
});

test("the offers of a session go when it ends", async () => {
  const desktop = await sheetPage();
  await screenshot(desktop);
  await waitFor(() => actState().offers.length === 1);
  await controller.handlePanelRequest({ cmd: "end" });
  await waitFor(() => actState().offers.length === 0);
});

for (const capabilities of [["act.screenshots"], []]) {
  test(`a click on a checkbox returns its state before and after the click, Desktop capabilities [${capabilities.join()}]`, async () => {
    const desktop = await actSession({ capabilities });
    const box = (checked: boolean): DomNode => ["INPUT", { type: "checkbox", "aria-label": "Squash commits", $id: 51, $checked: checked }];
    page(box(false));
    stage.ax = { 51: { role: "checkbox", name: "Squash commits" } };
    assert.equal(await readPage(desktop), "field [Squash commits](#e1) (unchecked)");
    stage.onRelease = () => {
      page(box(true));
      return {};
    };
    const done = resultOf(await commit(desktop, await prepare(desktop, { click: { element: "e1", button: "left", click_count: 1 } })));
    if (capabilities.length > 0) {
      assert.deepEqual(done["control"], { before: ["unchecked"], after: ["checked"] });
    } else {
      assert.ok(!("control" in done), JSON.stringify(done));
    }
  });
}

test("a click on a button that is no control, or on a control gone after the click, reports no state or a null state after", async () => {
  const desktop = await actSession({ capabilities: ["act.screenshots"] });
  page(["BUTTON", { $id: 52 }, "Save"], ["BUTTON", { "aria-expanded": "false", $id: 53 }, "Advanced"]);
  stage.ax = { 52: { role: "button", name: "Save" }, 53: { role: "button", name: "Advanced" } };
  assert.equal(await readPage(desktop), "[Save](#e1)[Advanced](#e2) (collapsed)");
  const plain = resultOf(await commit(desktop, await prepare(desktop, { click: { element: "e1", button: "left", click_count: 1 } }, "p1")));
  assert.ok(!("control" in plain));
  stage.onRelease = () => {
    page(["BUTTON", { $id: 52 }, "Save"]);
    return {};
  };
  const gone = resultOf(await commit(desktop, await prepare(desktop, { click: { element: "e2", button: "left", click_count: 1 } }, "p2")));
  assert.deepEqual(gone["control"], { before: ["collapsed"], after: null });
});

const SIGN_IN: DomNode[] = [
  [
    "FORM",
    { action: "/login", method: "post" },
    ["INPUT", { type: "text", "aria-label": "Username", $id: 61 }],
    ["INPUT", { type: "password", "aria-label": "Password", $id: 62, $value: "hunter2-SECRET" }],
  ],
];

for (const capabilities of [["act.screenshots"], []]) {
  test(`typing into a sign-in form names the password field, never its value, in the prepared report, Desktop capabilities [${capabilities.join()}]`, async () => {
    const desktop = await actSession({ capabilities });
    page(...SIGN_IN);
    stage.ax = { 61: { role: "textbox", name: "Username" }, 62: { role: "textbox", name: "Password" } };
    await readPage(desktop);
    const report = await prepare(desktop, { type: { element: "e1", text: "anna", replace: false } });
    assert.equal(report.report?.user_step, "password");
    assert.equal(report.report?.step_field, capabilities.length > 0 ? "Password" : undefined);
    assert.ok(capabilities.length > 0 || !("step_field" in (report.report ?? {})));
    assert.doesNotMatch(JSON.stringify(desktop.received), /hunter2/);
  });
}

test("typing into a long settings form with a password field far away is plain input with no step field", async () => {
  const desktop = await actSession({ capabilities: ["act.screenshots"] });
  page([
    "FORM",
    { action: "/settings", method: "post" },
    ["INPUT", { type: "text", "aria-label": "Merge request title template", $id: 71 }],
    ["TEXTAREA", { "aria-label": "Merge request description template", $id: 72 }],
    ["INPUT", { type: "text", "aria-label": "Squash commit message template", $id: 73 }],
    ["INPUT", { type: "checkbox", "aria-label": "Delete source branch", $id: 74, $checked: true }],
    ["INPUT", { type: "password", "aria-label": "Webhook secret token", $id: 75 }],
  ]);
  stage.ax = { 71: { role: "textbox", name: "Merge request title template" } };
  await readPage(desktop);
  const report = await prepare(desktop, { type: { element: "e1", text: "Draft: %{title}", replace: true } });
  assert.deepEqual([report.report?.kind, report.report?.user_step, report.report?.step_field], ["input", null, undefined]);
});

test("the step field label passes the secret filter", async () => {
  const desktop = await actSession({ capabilities: ["act.screenshots"] });
  page(["INPUT", { type: "password", "aria-label": "Token glpat-" + "abcdefghijklmnopqrstuvwxyz", $id: 81 }]);
  stage.ax = { 81: { role: "textbox", name: "Token glpat-" + "abcdefghijklmnopqrstuvwxyz" } };
  await readPage(desktop);
  const report = await prepare(desktop, { type: { element: "e1", text: "x", replace: false } });
  assert.equal(report.report?.step_field, "Token [ukryto sekret]");
  assert.doesNotMatch(JSON.stringify(desktop.received), /glpat/);
});
