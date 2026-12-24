import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, test } from "node:test";
import {
  createController,
  RECONNECT_ALARM,
  type Controller,
  type ControllerDeps,
} from "../src/sw/controller.ts";
import { DESKTOP_HELLO_TIMEOUT_MS } from "../src/sw/link.ts";
import { PAIRING_WINDOW_SECS } from "../src/sw/protocol.ts";
import { generateEcdhKeyPair, randomBytes } from "../src/sw/crypto.ts";
import { CDP_COMMAND_TIMEOUT_MS, CDP_METHODS } from "../src/sw/debugger.ts";
import { checkTarget } from "../src/sw/consent.ts";
import { serialized } from "../src/sw/session.ts";
import type { LinkStatus, SessionState } from "../src/shared/types.ts";
import { installFakeChrome, MemoryKeyStore, waitFor, type FakeChrome } from "./support/fake-chrome.ts";
import {
  FakeDesktop,
  HANDSHAKE_STEP_TIMEOUT_MS,
  ManualClock,
  type FakeDesktopOptions,
  type SessionPolicy,
} from "./support/fake-desktop.ts";
import { RecordingCanvas, FAKE_JPEG } from "./support/fake-canvas.ts";
import { domSnapshot } from "./support/dom.ts";
import { sameHmacKey } from "./support/keys.ts";

const EXTENSION_ORIGIN = "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda/";
const snapshotSample: unknown = JSON.parse(
  readFileSync(new URL("./data/domsnapshot-sample.json", import.meta.url), "utf8"),
);

let fake: FakeChrome;
let keyStore: MemoryKeyStore;
let controller: Controller;
let canvas: RecordingCanvas;

function testController(extra: Partial<ControllerDeps> = {}): Controller {
  return createController({
    channel: "dev",
    browser: { brand: "Google Chrome", major: 159 },
    keyStore,
    randomBytes,
    generateKeyPair: generateEcdhKeyPair,
    canvas,
    ...extra,
  });
}

beforeEach(() => {
  fake = installFakeChrome();
  keyStore = new MemoryKeyStore();
  canvas = new RecordingCanvas();
  controller = testController();
  fake.onRemoved.addListener((tabId) => void controller.tabRemoved(tabId));
  fake.onUpdated.addListener((tabId, change) => void controller.tabUpdated(tabId, change));
  fake.onCreated.addListener((tab) => void controller.tabCreated(tab.id, tab.openerTabId));
  fake.onGroupRemoved.addListener((group) => void controller.groupRemoved(group.id));
  fake.onDeterminingFilename.addListener((item, suggest) => controller.determiningFilename(item, suggest));
  fake.onDetach.addListener((source, reason) => {
    if (source.tabId !== undefined) {
      void controller.debuggerDetached(source.tabId, reason);
    }
  });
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

function latestDesktop(options: Partial<FakeDesktopOptions> = {}, pairings?: FakeDesktop["pairings"]): FakeDesktop {
  const connection = fake.nativeConnections.at(-1);
  assert.ok(connection !== undefined, "the extension opened no native port");
  assert.equal(connection.name, "dev.speedwave.browser");
  const desktop = new FakeDesktop(connection.hostEnd, { extensionOrigin: EXTENSION_ORIGIN, ...options });
  for (const [id, record] of pairings ?? []) {
    desktop.pairings.set(id, record);
  }
  desktop.hello();
  return desktop;
}

async function unpairedAndClosed(): Promise<void> {
  await controller.start();
  const desktop = latestDesktop();
  await waitFor(() => status().state === "unpaired" && !desktop.port.connected && desktop.received.length === 1);
}

async function pairedAndReady(options: Partial<FakeDesktopOptions> = {}): Promise<FakeDesktop> {
  await unpairedAndClosed();
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "pair" }), { ok: true, detail: "pairing" });
  const desktop = latestDesktop({ pairingWindowOpen: true, ...options });
  await waitFor(() => status().state === "code");
  assert.equal(status().code, desktop.code);
  assert.ok(desktop.confirm(status().code ?? ""));
  await waitFor(() => status().state === "ready" && desktop.authenticated && fake.session.data.has("active_project"));
  return desktop;
}

function body(desktop: FakeDesktop, type: string): Record<string, unknown> {
  const frame = desktop.received.find((f) => f.type === type);
  assert.ok(frame !== undefined, `no ${type} frame`);
  return JSON.parse(frame.body) as Record<string, unknown>;
}

test("the pairing code carries the end of the pairing window, counted from when the code is shown", async () => {
  let now = 5_000_000;
  controller = testController({ now: () => now });
  await unpairedAndClosed();
  await controller.handlePanelRequest({ cmd: "pair" });
  latestDesktop({ pairingWindowOpen: true });
  await waitFor(() => status().state === "code");
  assert.equal(status().expiresAt, 5_000_000 + PAIRING_WINDOW_SECS * 1000);
  now += 1000;
  assert.equal(status().expiresAt, 5_000_000 + PAIRING_WINDOW_SECS * 1000);
});

test("cancelling a pairing closes the connection at once and leaves the extension unpaired without a code", async () => {
  await unpairedAndClosed();
  await controller.handlePanelRequest({ cmd: "pair" });
  const desktop = latestDesktop({ pairingWindowOpen: true });
  await waitFor(() => status().state === "code");
  const link = controller.link;
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "cancel_pairing" }), { ok: true, detail: "cancelled" });
  await waitFor(() => link?.isClosed === true && !desktop.port.connected);
  assert.deepEqual(status(), { state: "unpaired", code: null, expiresAt: null, error: null });
  assert.ok(!desktop.received.some((f) => f.type === "auth.hello"));
  assert.equal(keyStore.key, null);
});

test("cancelling when no pairing runs changes nothing", async () => {
  const desktop = await pairedAndReady();
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "cancel_pairing" }), { ok: true, detail: "nothing to cancel" });
  assert.ok(desktop.port.connected);
  assert.equal(status().state, "ready");
});

test("handshake fills ext.hello and an unpaired extension closes the connection instead of waiting for the gesture", async () => {
  await controller.start();
  const clock = new ManualClock();
  const desktop = latestDesktop({ clock });
  await waitFor(() => status().state === "unpaired" && !desktop.port.connected && desktop.received.length === 1);
  const hello = body(desktop, "ext.hello");
  assert.equal(hello["channel"], "dev");
  assert.equal(hello["pairing_id"], null);
  assert.deepEqual(hello["capabilities"], ["level.browse", "level.act", "act.screenshots"]);
  assert.deepEqual(hello["browser"], { brand: "Google Chrome", major: 159 });
  assert.deepEqual(hello["limits"], { max_frame_to_extension: 524288, max_frame_to_desktop: 8388608 });
  assert.match(String(hello["ext_install_id"]), /^[0-9a-f-]{36}$/);
  assert.equal(fake.local.data.get("ext_install_id"), hello["ext_install_id"]);
  assert.equal(desktop.received.length, 1, "nothing is sent before the person asks for pairing");
  clock.advance(HANDSHAKE_STEP_TIMEOUT_MS);
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.deepEqual(status(), { state: "unpaired", code: null, expiresAt: null, error: null });
  assert.ok(!desktop.sent.some((f) => f.type === "error"));
});

test("the worker start removes the site confirmations an older version stored in the profile", async () => {
  fake.local.data.set("confirmed_origins", ["https://docs.example.org"]);
  await controller.start();
  assert.equal(fake.local.data.has("confirmed_origins"), false);
});

test("a link without desktop.hello for 35 s closes as disconnected and Connect opens a new one", async () => {
  assert.equal(DESKTOP_HELLO_TIMEOUT_MS, 5_000 + HANDSHAKE_STEP_TIMEOUT_MS);
  const clock = new ManualClock();
  controller = testController({ clock });
  await controller.start();
  const link = controller.link;
  assert.ok(link !== null);
  const silent = fake.nativeConnections.at(-1);
  assert.ok(silent !== undefined);
  await waitFor(() => status().state === "connecting");
  clock.advance(DESKTOP_HELLO_TIMEOUT_MS - 1);
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.equal(link.isClosed, false);
  assert.equal(status().state, "connecting");
  clock.advance(1);
  await waitFor(() => link.isClosed && !silent.hostEnd.connected);
  assert.deepEqual(status(), { state: "disconnected", code: null, expiresAt: null, error: null });

  assert.deepEqual(await controller.handlePanelRequest({ cmd: "connect" }), { ok: true, detail: "connecting" });
  assert.notEqual(controller.link, link);
  assert.equal(fake.nativeConnections.length, 2);
  const desktop = latestDesktop();
  await waitFor(() => status().state === "unpaired" && desktop.received.length === 1);
});

test("desktop.hello stops the extension's handshake timer", async () => {
  const clock = new ManualClock();
  controller = testController({ clock });
  await pairedAndReady();
  assert.equal(clock.pending, 0);
  clock.advance(DESKTOP_HELLO_TIMEOUT_MS);
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.equal(status().state, "ready");
  assert.equal(controller.link?.isReady, true);
});

test("Pair connects and sends pair.request on the new connection before Desktop's handshake step ends", async () => {
  await unpairedAndClosed();
  await controller.handlePanelRequest({ cmd: "pair" });
  const clock = new ManualClock();
  const desktop = latestDesktop({ pairingWindowOpen: true, clock });
  await waitFor(() => status().state === "code");
  assert.equal(fake.nativeConnections.length, 2);
  assert.deepEqual(
    desktop.received.map((f) => f.type),
    ["ext.hello", "pair.request", "pair.reveal"],
  );
  assert.equal(clock.pending, 0, "Desktop waits for the code, not for a handshake step");
});

test("a TIMEOUT from Desktop before authentication shows disconnected, not failed", async () => {
  const first = await pairedAndReady();
  first.port.disconnect();
  await waitFor(() => status().state === "disconnected");
  const link = await controller.connect();
  const clock = new ManualClock();
  const second = latestDesktop({ clock, ignore: ["auth.hello"] }, first.pairings);
  await waitFor(() => second.received.some((f) => f.type === "auth.hello"));
  clock.advance(HANDSHAKE_STEP_TIMEOUT_MS);
  await waitFor(() => link.isClosed);
  assert.deepEqual(status(), { state: "disconnected", code: null, expiresAt: null, error: null });
  assert.ok(keyStore.key !== null);
});

async function pairingNotStarted(): Promise<void> {
  await unpairedAndClosed();
  await controller.handlePanelRequest({ cmd: "pair" });
  const link = controller.link;
  latestDesktop({ pairingWindowOpen: false });
  await waitFor(() => link?.isClosed === true && status().error === "PAIRING_NOT_STARTED");
}

async function connectionClosedAfter(run: () => Promise<unknown>, options: Partial<FakeDesktopOptions> = {}): Promise<FakeDesktop> {
  const before = fake.nativeConnections.length;
  await run();
  assert.equal(fake.nativeConnections.length, before + 1);
  const link = controller.link;
  const desktop = latestDesktop(options);
  await waitFor(() => link?.isClosed === true);
  await link?.whenClosed();
  return desktop;
}

test("a pairing error survives the alarm's reconnect and the panel opening until the person connects again", async () => {
  await pairingNotStarted();
  const states: LinkStatus[] = [];
  fake.session.onChanged.addListener(() => states.push(status()));
  await connectionClosedAfter(() => controller.connect("alarm"));
  assert.deepEqual(status(), { state: "unpaired", code: null, expiresAt: null, error: "PAIRING_NOT_STARTED" });
  assert.ok(states.some((s) => s.state === "connecting" && s.error === "PAIRING_NOT_STARTED"));
  await connectionClosedAfter(() => controller.handlePanelRequest({ cmd: "open" }));
  assert.deepEqual(status(), { state: "unpaired", code: null, expiresAt: null, error: "PAIRING_NOT_STARTED" });
  await connectionClosedAfter(() => controller.handlePanelRequest({ cmd: "connect" }));
  assert.deepEqual(status(), { state: "unpaired", code: null, expiresAt: null, error: null });
});

test("a kept error clears once an alarm's connection reaches ready", async () => {
  const first = await pairedAndReady();
  first.port.disconnect();
  await waitFor(() => status().state === "disconnected");
  await controller.connect();
  const failing = latestDesktop({ ignore: ["auth.hello"] }, first.pairings);
  await waitFor(() => failing.received.some((f) => f.type === "auth.hello"));
  failing.end("INSTANCE_NOT_ALLOWED");
  await waitFor(() => status().error === "INSTANCE_NOT_ALLOWED" && controller.link?.isClosed === true);
  await controller.connect("alarm");
  const next = latestDesktop({}, first.pairings);
  await waitFor(() => next.authenticated && status().state === "ready");
  assert.deepEqual(status(), { state: "ready", code: null, expiresAt: null, error: null });
});

test("the reconnect alarm runs every minute, every 5 minutes after 10 failed attempts, and again every minute after ready", async () => {
  await unpairedAndClosed();
  await controller.link?.whenClosed();
  assert.equal(fake.alarms.get(RECONNECT_ALARM)?.periodInMinutes, 1);
  for (let attempt = 2; attempt <= 9; attempt++) {
    await connectionClosedAfter(() => controller.connect("alarm"));
  }
  assert.equal(fake.local.data.get("pairing_id"), undefined);
  assert.equal(fake.session.data.get("reconnect_failures"), 9);
  assert.equal(fake.alarms.get(RECONNECT_ALARM)?.periodInMinutes, 1);
  await connectionClosedAfter(() => controller.connect("alarm"));
  assert.equal(fake.alarms.get(RECONNECT_ALARM)?.periodInMinutes, 5);

  await controller.handlePanelRequest({ cmd: "pair" });
  const desktop = latestDesktop({ pairingWindowOpen: true });
  await waitFor(() => status().state === "code");
  assert.ok(desktop.confirm(status().code ?? ""));
  await waitFor(() => status().state === "ready");
  desktop.port.disconnect();
  await waitFor(() => controller.link?.isClosed === true);
  await controller.link?.whenClosed();
  assert.equal(fake.session.data.get("reconnect_failures"), 0);
  assert.equal(fake.alarms.get(RECONNECT_ALARM)?.periodInMinutes, 1);
});

test("host_missing turns the alarm off and only opening the panel or Check again tries again", async () => {
  await unpairedAndClosed();
  await controller.link?.whenClosed();
  assert.ok(fake.alarms.has(RECONNECT_ALARM));
  const runtime = fake.chrome["runtime"] as { lastError: { message: string } | undefined };
  const missing = async (run: () => Promise<unknown>): Promise<void> => {
    await run();
    const link = controller.link;
    const connection = fake.nativeConnections.at(-1);
    runtime.lastError = { message: "Specified native messaging host not found." };
    connection?.hostEnd.disconnect();
    await waitFor(() => link?.isClosed === true);
    await link?.whenClosed();
    runtime.lastError = undefined;
  };
  await missing(() => controller.connect("alarm"));
  assert.equal(status().state, "host_missing");
  assert.equal(fake.alarms.has(RECONNECT_ALARM), false);
  await missing(() => controller.handlePanelRequest({ cmd: "open" }));
  assert.equal(fake.alarms.has(RECONNECT_ALARM), false);
  await connectionClosedAfter(() => controller.handlePanelRequest({ cmd: "connect" }));
  assert.equal(status().state, "unpaired");
  assert.equal(fake.alarms.get(RECONNECT_ALARM)?.periodInMinutes, 1);
});

test("connect waits for the previous connection to finish closing before it opens a port", async () => {
  const { desktop, release } = await openingOnHungAttach();
  const old = controller.link;
  desktop.port.disconnect();
  await waitFor(() => old?.isClosed === true);
  const before = fake.nativeConnections.length;
  const connecting = controller.handlePanelRequest({ cmd: "connect" });
  const again = controller.connect("alarm");
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.equal(fake.nativeConnections.length, before);
  release();
  await connecting;
  assert.equal(await again, controller.link);
  assert.equal(fake.nativeConnections.length, before + 1);
  assert.equal(session(), null);
  assert.deepEqual(fake.session.data.get("lost_sessions"), ["s1"]);
});

test("an alarm and a panel waiting on the same closing connection open one port", async () => {
  const { desktop, release } = await openingOnHungAttach();
  const old = controller.link;
  desktop.port.disconnect();
  await waitFor(() => old?.isClosed === true);
  const before = fake.nativeConnections.length;
  const alarm = controller.connect("alarm");
  const panel = controller.handlePanelRequest({ cmd: "open" });
  release();
  await panel;
  assert.equal(await alarm, controller.link);
  await settle();
  assert.equal(fake.nativeConnections.length, before + 1);
});

test("pairing shows the code Desktop computes and stores a non-extractable key", async () => {
  const desktop = await pairedAndReady();
  assert.ok(keyStore.key !== null);
  assert.equal(keyStore.key.extractable, false);
  assert.equal(fake.local.data.get("pairing_id"), [...desktop.pairings.keys()][0]);
  assert.deepEqual(
    desktop.received.map((f) => f.type),
    ["ext.hello", "pair.request", "pair.reveal", "auth.hello", "auth.response"],
  );
  assert.equal(status().code, null);
});

test("a paired extension authenticates on the next connection", async () => {
  const first = await pairedAndReady();
  first.port.disconnect();
  await waitFor(() => status().state === "disconnected");
  await controller.connect();
  const second = latestDesktop({}, first.pairings);
  await waitFor(() => second.authenticated && status().state === "ready");
  assert.equal(body(second, "ext.hello")["pairing_id"], fake.local.data.get("pairing_id"));
  assert.deepEqual(
    second.received.map((f) => f.type),
    ["ext.hello", "auth.hello", "auth.response"],
  );
});

async function pairingEndsWith(code: string, end: (desktop: FakeDesktop) => void): Promise<void> {
  await unpairedAndClosed();
  await controller.handlePanelRequest({ cmd: "pair" });
  const link = controller.link;
  const desktop = latestDesktop({ pairingWindowOpen: true });
  await waitFor(() => status().state === "code");
  end(desktop);
  await waitFor(() => link?.isClosed === true && !desktop.port.connected);
  assert.deepEqual(status(), { state: "unpaired", code: null, expiresAt: null, error: code });
  assert.equal(keyStore.key, null);
}

test("pairing without an open Desktop window shows PAIRING_NOT_STARTED after Desktop closes the connection", async () => {
  await unpairedAndClosed();
  await controller.handlePanelRequest({ cmd: "pair" });
  const link = controller.link;
  const desktop = latestDesktop({ pairingWindowOpen: false });
  await waitFor(() => link?.isClosed === true && !desktop.port.connected);
  assert.deepEqual(status(), { state: "unpaired", code: null, expiresAt: null, error: "PAIRING_NOT_STARTED" });
  assert.equal(keyStore.key, null);
});

test("a code rejected in Desktop shows AUTH_FAILED after Desktop closes the connection", async () => {
  await pairingEndsWith("AUTH_FAILED", (desktop) => desktop.reject());
});

test("a pairing window that expires while the code is shown shows TIMEOUT after Desktop closes the connection", async () => {
  await pairingEndsWith("TIMEOUT", (desktop) => desktop.end("TIMEOUT"));
});

test("PAIRING_REVOKED deletes the key and the pairing id and shows unpaired", async () => {
  const first = await pairedAndReady();
  first.port.disconnect();
  await waitFor(() => status().state === "disconnected");
  const link = await controller.connect();
  latestDesktop();
  await waitFor(() => keyStore.key === null && fake.local.data.get("pairing_id") === undefined);
  await waitFor(() => link.isClosed && status().state === "unpaired");
  assert.equal(status().error, "PAIRING_REVOKED");
});

test("a port that closes while auth.challenge is handled keeps the link closed when auth.ok follows", async () => {
  const first = await pairedAndReady();
  first.port.disconnect();
  await waitFor(() => status().state === "disconnected");

  let release = (): void => undefined;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  const subtle = globalThis.crypto.subtle;
  const importKey = subtle.importKey;
  let deriving = false;
  subtle.importKey = (async (...args: Parameters<SubtleCrypto["importKey"]>) => {
    deriving = true;
    await gate;
    return importKey.apply(subtle, args);
  }) as SubtleCrypto["importKey"];
  try {
    const link = await controller.connect();
    const second = latestDesktop({}, first.pairings);
    await waitFor(() => deriving && second.authenticated);
    second.port.disconnect();
    await waitFor(() => link.isClosed && status().state === "disconnected");
    release();
    await new Promise((resolve) => setTimeout(resolve, 50));
    assert.equal(link.isReady, false);
    assert.equal(link.isClosed, true);
    assert.equal(status().state, "disconnected");
  } finally {
    subtle.importKey = importKey;
    release();
  }
});

test("pair.revoke from Desktop deletes the key", async () => {
  const desktop = await pairedAndReady();
  desktop.send("pair.revoke", { pairing_id: [...desktop.pairings.keys()][0] });
  await waitFor(() => keyStore.key === null && fake.local.data.get("pairing_id") === undefined);
});

test("only pair.revoke is refused before authentication: it closes the connection with BAD_FRAME and keeps the key", async () => {
  const first = await pairedAndReady();
  const pairingId = fake.local.data.get("pairing_id");
  first.port.disconnect();
  await waitFor(() => status().state === "disconnected");
  await controller.connect();
  const impostor = latestDesktop();
  impostor.send("pair.revoke", { pairing_id: pairingId });
  await waitFor(() => status().state === "failed");
  assert.equal(status().error, "BAD_FRAME");
  assert.ok(keyStore.key !== null);
  assert.equal(fake.local.data.get("pairing_id"), pairingId);
});

test("a bad proof in auth.challenge fails with AUTH_FAILED, sends no auth.response and keeps the key", async () => {
  const first = await pairedAndReady();
  const pairingId = fake.local.data.get("pairing_id");
  first.port.disconnect();
  await waitFor(() => status().state === "disconnected");
  const link = await controller.connect();
  const second = latestDesktop({ badProof: "auth.challenge" }, first.pairings);
  await waitFor(() => link.isClosed && !second.port.connected);
  assert.deepEqual(status(), { state: "failed", code: null, expiresAt: null, error: "AUTH_FAILED" });
  assert.deepEqual(
    second.received.map((f) => f.type),
    ["ext.hello", "auth.hello", "bye"],
  );
  assert.deepEqual(body(second, "bye"), { reason: "auth_failed" });
  assert.equal(second.authenticated, false);
  assert.ok(keyStore.key !== null);
  assert.equal(fake.local.data.get("pairing_id"), pairingId);
});

test("a bad proof in pair.done fails with AUTH_FAILED and stores neither the key nor the pairing id", async () => {
  await unpairedAndClosed();
  await controller.handlePanelRequest({ cmd: "pair" });
  const link = controller.link;
  const desktop = latestDesktop({ pairingWindowOpen: true, badProof: "pair.done" });
  await waitFor(() => status().state === "code");
  assert.ok(desktop.confirm(status().code ?? ""));
  await waitFor(() => link?.isClosed === true && !desktop.port.connected);
  assert.deepEqual(status(), { state: "failed", code: null, expiresAt: null, error: "AUTH_FAILED" });
  assert.deepEqual(
    desktop.received.map((f) => f.type),
    ["ext.hello", "pair.request", "pair.reveal", "bye"],
  );
  assert.equal(keyStore.key, null);
  assert.equal(fake.local.data.get("pairing_id"), undefined);
});

async function refusedBeforeAuthOk(
  options: Partial<FakeDesktopOptions>,
  reached: (desktop: FakeDesktop) => boolean,
  frame: (desktop: FakeDesktop) => void,
): Promise<FakeDesktop> {
  const first = await pairedAndReady();
  first.port.disconnect();
  await waitFor(() => status().state === "disconnected");
  const link = await controller.connect();
  const desktop = latestDesktop(options, first.pairings);
  await waitFor(() => reached(desktop));
  frame(desktop);
  await waitFor(() => link.isClosed && desktop.errors.length > 0);
  assert.deepEqual(desktop.errors, ["BAD_FRAME"]);
  assert.deepEqual(status(), { state: "failed", code: null, expiresAt: null, error: "BAD_FRAME" });
  assert.equal(link.isReady, false);
  assert.equal(session(), null);
  assert.equal(desktop.results.size, 0);
  assert.ok(!desktop.received.some((f) => f.type === "op.result" || f.type === "event"));
  assert.ok(keyStore.key !== null);
  return desktop;
}

const awaitingChallenge: Partial<FakeDesktopOptions> = { ignore: ["auth.hello"] };
const challengeSent = (desktop: FakeDesktop): boolean => desktop.received.some((f) => f.type === "auth.hello");
const awaitingAuthOk: Partial<FakeDesktopOptions> = { holdAuthOk: true };
const responseSent = (desktop: FakeDesktop): boolean => desktop.received.some((f) => f.type === "auth.response");

test("session.open before authentication is BAD_FRAME and opens no session", async () => {
  fake.addTab({ id: 7, active: true });
  await refusedBeforeAuthOk(awaitingChallenge, challengeSent, (desktop) => {
    fake.session.data.set("pending_tabs", [7]);
    desktop.openSession("s1", "speedwave");
  });
  assert.ok(!fake.attached.has(7));
});

test("session.open with a valid MAC after auth.response and before auth.ok is BAD_FRAME and opens no session", async () => {
  fake.addTab({ id: 7, active: true });
  await refusedBeforeAuthOk(awaitingAuthOk, responseSent, (desktop) => {
    fake.session.data.set("pending_tabs", [7]);
    desktop.openSession("s1", "speedwave");
  });
  assert.ok(!fake.attached.has(7));
});

test("op.call before authentication is BAD_FRAME and gets no op.result", async () => {
  await refusedBeforeAuthOk(awaitingChallenge, challengeSent, (desktop) => void desktop.call("s1", "list_tabs", null));
});

test("op.call with a valid MAC after auth.response and before auth.ok is BAD_FRAME and gets no op.result", async () => {
  await refusedBeforeAuthOk(awaitingAuthOk, responseSent, (desktop) => void desktop.call("s1", "list_tabs", null));
});

test("auth.ok without a MAC before auth.response is BAD_FRAME and the link never becomes ready", async () => {
  await refusedBeforeAuthOk(awaitingChallenge, challengeSent, (desktop) => void desktop.send("auth.ok", {}));
});

test("a frame with the expected seq and a bad MAC closes the connection with BAD_MAC", async () => {
  const desktop = await pairedAndReady();
  const next = desktop.build("session.close", { reason: "closed" });
  assert.notEqual(next.mac, "A".repeat(43));
  desktop.sendRaw({ ...next, mac: "A".repeat(43) });
  await waitFor(() => status().state === "failed" && desktop.errors.includes("BAD_MAC"));
  assert.equal(status().error, "BAD_MAC");
});

test("a frame with a valid MAC and a skipped seq closes the connection with BAD_MAC", async () => {
  const desktop = await pairedAndReady();
  desktop.build("session.close", { reason: "closed" });
  const skipped = desktop.build("session.close", { reason: "closed" });
  desktop.sendRaw(skipped);
  await waitFor(() => status().state === "failed" && desktop.errors.includes("BAD_MAC"));
  assert.equal(status().error, "BAD_MAC");
});

test("an unknown frame type closes the connection with BAD_FRAME", async () => {
  await controller.start();
  const connection = fake.nativeConnections.at(-1);
  assert.ok(connection !== undefined);
  const desktop = new FakeDesktop(connection.hostEnd, { extensionOrigin: EXTENSION_ORIGIN });
  desktop.sendRaw({ v: 1, type: "op.prepare", id: "x1", re: null, seq: null, session: null, body: "{}", mac: null });
  await waitFor(() => status().state === "failed");
  assert.equal(status().error, "BAD_FRAME");
});

test("no common protocol version asks for an extension update", async () => {
  await controller.start();
  const desktop = latestDesktop({ protocolMin: 2, protocolMax: 3 });
  await waitFor(() => status().state === "update_extension" && desktop.received.some((f) => f.type === "bye"));
  assert.deepEqual(body(desktop, "bye"), { reason: "update" });
});

test("Add this tab opens a session, groups the tab, attaches the debugger and reports tab.added", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true, url: "https://example.com/inbox?id=1#x", title: "Inbox" });
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" }), {
    ok: true,
    detail: "session_requested",
  });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => desktop.events.length === 1);
  assert.deepEqual(desktop.events[0], { kind: "tab.added", tab: "t1", origin: "https://example.com", title: "Inbox", blocker: null });
  const groupId = fake.tabs.get(7)?.groupId ?? -1;
  assert.equal(fake.groupTitles.get(groupId), "Speedwave: speedwave");
  assert.ok(fake.attached.has(7));
  assert.equal(session()?.tabs[0]?.ref, "t1");

  fake.addTab({ id: 8, url: "http://localhost:8080/a", title: "Local" });
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 8, projectLabel: "speedwave" }), { ok: true, detail: "added" });
  assert.equal(fake.tabs.get(8)?.groupId, groupId);
  await waitFor(() => desktop.events.length === 2);
  assert.deepEqual(desktop.events[1], { kind: "tab.added", tab: "t2", origin: "http://localhost:8080", title: "Local", blocker: null });
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 8, projectLabel: "speedwave" }), {
    ok: true,
    detail: "already_in_session",
  });
});

test("Add this tab clicked again before session.open sends one session.request and adds every tab to the opened session", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true, url: "https://example.com/a", title: "A" });
  fake.addTab({ id: 8, url: "https://example.org/b", title: "B" });
  const answers = await Promise.all([
    controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" }),
    controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" }),
    controller.handlePanelRequest({ cmd: "add_tab", tabId: 8, projectLabel: "speedwave" }),
  ]);
  assert.deepEqual(
    answers.map((a) => (a.ok ? a.detail : a.error)),
    ["session_requested", "queued_for_session", "queued_for_session"],
  );
  assert.deepEqual(fake.session.data.get("pending_tabs"), [7, 8]);
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => desktop.events.length === 2);
  assert.deepEqual(desktop.events, [
    { kind: "tab.added", tab: "t1", origin: "https://example.com", title: "A", blocker: null },
    { kind: "tab.added", tab: "t2", origin: "https://example.org", title: "B", blocker: null },
  ]);
  assert.deepEqual(
    session()?.tabs.map((t) => [t.ref, t.tabId]),
    [
      ["t1", 7],
      ["t2", 8],
    ],
  );
  assert.equal(fake.tabs.get(8)?.groupId, fake.tabs.get(7)?.groupId);
  assert.equal(fake.session.data.get("pending_tabs"), undefined);
  assert.equal(desktop.received.filter((f) => f.type === "session.request").length, 1);
});

test("losing the connection while a session request is pending clears it", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.port.disconnect();
  await waitFor(() => status().state === "disconnected" && fake.session.data.get("pending_tabs") === undefined);
  await controller.connect();
  const next = latestDesktop({}, desktop.pairings);
  await waitFor(() => next.authenticated && status().state === "ready" && fake.session.data.has("active_project"));
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" }), {
    ok: true,
    detail: "session_requested",
  });
  await waitFor(() => next.sessionRequests === 1);
});

test("project.active after auth.ok names the project and session.request carries the label the panel showed", async () => {
  const desktop = await pairedAndReady();
  assert.equal(fake.session.data.get("active_project"), "speedwave");
  fake.addTab({ id: 7, active: true });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  assert.deepEqual(desktop.requestedProjects, ["speedwave"]);
  desktop.announce("other");
  await waitFor(() => fake.session.data.get("active_project") === "other");
  desktop.announce(null);
  await waitFor(() => fake.session.data.get("active_project") === null);
});

test("Add this tab without a session is refused without a project, without a label or after the project changed", async () => {
  const desktop = await pairedAndReady({ activeProject: null });
  fake.addTab({ id: 7, active: true });
  await assert.rejects(controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" }), /project changed/);
  desktop.announce("other");
  await waitFor(() => fake.session.data.get("active_project") === "other");
  await assert.rejects(controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 }), /project changed/);
  await assert.rejects(controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" }), /project changed/);
  assert.equal(fake.session.data.get("pending_tabs"), undefined);
  assert.equal(desktop.sessionRequests, 0);
});

test("a tab joins an open session without a label and is refused under a label of another project", async () => {
  const desktop = await pairedAndReady();
  desktop.openSession("s1", "speedwave");
  await waitFor(() => session() !== null);
  fake.addTab({ id: 7, active: true });
  fake.addTab({ id: 8 });
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 }), { ok: true, detail: "added" });
  await assert.rejects(controller.handlePanelRequest({ cmd: "add_tab", tabId: 8, projectLabel: "other" }), /project changed/);
  assert.equal(session()?.tabs.length, 1);
});

test("the active project is forgotten when the connection closes", async () => {
  const desktop = await pairedAndReady();
  desktop.port.disconnect();
  await waitFor(() => status().state === "disconnected");
  assert.equal(fake.session.data.has("active_project"), false);
});

async function sessionWithTabs(): Promise<FakeDesktop> {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true, url: "https://example.com/page", title: "Example page" });
  fake.addTab({ id: 8, url: "https://docs.example.org/x", title: "Docs" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => desktop.events.length === 1);
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 8, projectLabel: "speedwave" });
  await waitFor(() => desktop.events.length === 2);
  return desktop;
}

async function result(desktop: FakeDesktop, id: string): Promise<Record<string, unknown>> {
  await waitFor(() => desktop.results.has(id));
  return desktop.results.get(id) ?? {};
}

test("list_tabs returns the session tabs with their current title and origin", async () => {
  const desktop = await sessionWithTabs();
  const tab = fake.tabs.get(8);
  assert.ok(tab !== undefined);
  tab.title = "Docs renamed";
  const res = await result(desktop, desktop.call("s1", "list_tabs", null));
  assert.deepEqual(res, {
    result: {
      tabs: [
        { tab: "t1", title: "Example page", origin: "https://example.com" },
        { tab: "t2", title: "Docs renamed", origin: "https://docs.example.org" },
      ],
    },
    error: null,
  });
});

test("list_tabs gives the stored title and origin of a session tab that navigated to a page without a web origin", async () => {
  const desktop = await sessionWithTabs();
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.url = "file:///home/user/secret-report-2026.pdf";
  tab.title = "secret-report-2026.pdf";
  assert.deepEqual(await result(desktop, desktop.call("s1", "list_tabs", null)), {
    result: {
      tabs: [
        { tab: "t1", title: "Example page", origin: "https://example.com" },
        { tab: "t2", title: "Docs", origin: "https://docs.example.org" },
      ],
    },
    error: null,
  });
  assert.doesNotMatch(JSON.stringify(desktop.received), /secret-report/);
  assert.deepEqual(
    session()?.tabs.map((t) => t.ref),
    ["t1", "t2"],
  );
});

test("tab.added and list_tabs carry a title over 512 code points cut to 512, also from the stored title when CDP times out", async () => {
  controller = testController({ cdpTimeoutMs: 50 });
  const desktop = await pairedAndReady();
  const long = "\u{1f600}".repeat(600);
  const cut = "\u{1f600}".repeat(512);
  fake.addTab({ id: 7, active: true, url: "https://example.com/page", title: long });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => desktop.events.length === 1);
  assert.deepEqual(desktop.events[0], { kind: "tab.added", tab: "t1", origin: "https://example.com", title: cut, blocker: null });
  assert.equal(session()?.tabs[0]?.title, cut);

  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.title = "x".repeat(513);
  assert.deepEqual(await result(desktop, desktop.call("s1", "list_tabs", null)), {
    result: { tabs: [{ tab: "t1", title: "x".repeat(512), origin: "https://example.com" }] },
    error: null,
  });

  fake.hung.add(7);
  assert.deepEqual(await result(desktop, desktop.call("s1", "list_tabs", null)), {
    result: { tabs: [{ tab: "t1", title: cut, origin: "https://example.com" }] },
    error: null,
  });
  assert.equal(status().state, "ready");
});

test("a lone surrogate in a tab title or the page text goes out as U+FFFD and the connection stays", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true, url: "https://example.com/page", title: "Inbox \ud800" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => desktop.events.length === 1);
  assert.deepEqual(desktop.events[0], { kind: "tab.added", tab: "t1", origin: "https://example.com", title: "Inbox �", blocker: null });

  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.title = "\udc00 renamed";
  assert.deepEqual(await result(desktop, desktop.call("s1", "list_tabs", null)), {
    result: { tabs: [{ tab: "t1", title: "� renamed", origin: "https://example.com" }] },
    error: null,
  });

  const snapshot = structuredClone(snapshotSample) as { strings: string[] };
  snapshot.strings[11] = "Visible \ud800 heading";
  fake.snapshots.set(7, snapshot);
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), {
    result: {
      tab: "t1",
      origin: "https://example.com",
      text: "# Visible � heading\nParagraph with spaces\n[Frame 1: https://example.com]\nSame-origin frame text",
      cursor: null,
      skipped_frames: [{ origin: "https://ads.other.example", reason: "origin_not_allowed" }],
    },
    error: null,
  });
  assert.equal(status().state, "ready");
  assert.deepEqual(desktop.errors, []);
});

test("read_page returns visible text only, never input values or scripts", async () => {
  const desktop = await sessionWithTabs();
  fake.snapshots.set(7, snapshotSample);
  const res = await result(desktop, desktop.call("s1", "read_page", "t1"));
  assert.deepEqual(res, {
    result: {
      tab: "t1",
      origin: "https://example.com",
      text: "# Visible heading\nParagraph with spaces\n[Frame 1: https://example.com]\nSame-origin frame text",
      cursor: null,
      skipped_frames: [{ origin: "https://ads.other.example", reason: "origin_not_allowed" }],
    },
    error: null,
  });
  assert.doesNotMatch(JSON.stringify(desktop.received), /SECRET/);
  const snapshotCall = fake.cdpCalls.find((c) => c.method === "DOMSnapshot.captureSnapshot");
  assert.deepEqual(snapshotCall?.params, { computedStyles: [] });
  for (const call of fake.cdpCalls) {
    assert.ok((CDP_METHODS as readonly string[]).includes(call.method), call.method);
  }
});

function fixture(name: string): unknown {
  return JSON.parse(readFileSync(new URL(`./data/${name}.json`, import.meta.url), "utf8"));
}

function childFrame(sessionId: string, url: string, parent: string | null = null) {
  return { sessionId, targetId: `T-${sessionId}`, type: "iframe", url, parent };
}

test("read_page reads frame sessions of the tab's origin, skips ads and foreign origins, and lists them", async () => {
  const desktop = await sessionWithTabs();
  fake.snapshots.set(7, fixture("snapshot-page"));
  fake.frameTargets.set(7, [
    childFrame("S1", "https://example.com/embedded"),
    childFrame("S2", "https://example.com/attach-url", "S1"),
    childFrame("S3", "https://down.example/frame"),
    childFrame("S4", "https://gone.example/frame"),
  ]);
  fake.sessionSnapshots.set("S1", fixture("snapshot-child"));
  fake.sessionSnapshots.set("S2", fixture("snapshot-foreign"));
  fake.cdpErrors.set("S3:DOMSnapshot.captureSnapshot", { code: -32000, message: "Internal error" });
  fake.cdpErrors.set("S4:DOMSnapshot.captureSnapshot", { code: -32001, message: "Session with given id not found." });
  fake.frameTrees.set("7", {
    frameTree: { frame: { id: "F0" }, childFrames: [{ frame: { id: "AD1", adFrameStatus: { adFrameType: "root" } } }] },
  });
  const res = await result(desktop, desktop.call("s1", "read_page", "t1"));
  assert.deepEqual(res, {
    result: {
      tab: "t1",
      origin: "https://example.com",
      text: [
        "# Title here",
        "- [Home](#e101)",
        "- Plain item",
        "Read [the docs](#e103) now.",
        "anchor text",
        "nested",
        "line1",
        "line2",
        "a b",
        "[Frame 1: https://example.com]",
        "Srcdoc text [srcdoc link](#f1e201)",
        "[Frame 2: https://example.com]",
        "## Child heading",
        "[child link](#f2e7)",
      ].join("\n"),
      cursor: null,
      skipped_frames: [
        { origin: "https://sub.example.com", reason: "origin_not_allowed" },
        { origin: "https://sub.example.com", reason: "origin_not_allowed" },
        { origin: "https://example.com", reason: "ad" },
        { origin: null, reason: "origin_not_allowed" },
        { origin: "https://other.example", reason: "origin_not_allowed" },
        { origin: "https://evil.example", reason: "origin_not_allowed" },
        { origin: "https://down.example", reason: "unavailable" },
      ],
    },
    error: null,
  });
  assert.doesNotMatch(JSON.stringify(desktop.received), /SECRET|HREF/);
  const frameTreeTargets = fake.cdpCalls.filter((c) => c.method === "Page.getFrameTree").map((c) => c.sessionId ?? null);
  assert.deepEqual(frameTreeTargets, [null, "S1", "S2"]);
  for (const call of fake.cdpCalls) {
    assert.ok((CDP_METHODS as readonly string[]).includes(call.method), call.method);
  }
});

test("read_page replaces secrets, pages the text with the cursor and keeps at most 64 skipped frames", async () => {
  const desktop = await sessionWithTabs();
  const token = "ghp_" + "Z".repeat(30);
  const long = "w ".repeat(30_000) + token + " end";
  const snapshot = {
    strings: ["https://example.com/", "#document", "BODY", "#text", long, "IFRAME"],
    documents: [
      {
        documentURL: 0,
        nodes: { parentIndex: [-1, 0, 1], nodeType: [9, 1, 3], nodeName: [1, 2, 3], nodeValue: [-1, -1, 4] },
        layout: { nodeIndex: [0, 1, 2] },
      },
    ],
  };
  fake.snapshots.set(7, snapshot);
  fake.frameTargets.set(
    7,
    Array.from({ length: 70 }, (_, i) => childFrame(`D${i}`, `https://down${i}.example/`)),
  );
  for (let i = 0; i < 70; i++) {
    fake.cdpErrors.set(`D${i}:DOMSnapshot.captureSnapshot`, { code: -32000, message: "x" });
  }
  const first = (await result(desktop, desktop.call("s1", "read_page", "t1")))["result"] as Record<string, unknown>;
  assert.equal([...(first["text"] as string)].length, 48_000);
  assert.equal(first["cursor"], 48_000);
  assert.equal((first["skipped_frames"] as unknown[]).length, 64);
  assert.deepEqual((first["skipped_frames"] as unknown[])[0], { origin: "https://down0.example", reason: "unavailable" });
  const second = (await result(desktop, desktop.call("s1", "read_page", "t1", 48_000)))["result"] as Record<string, unknown>;
  assert.match(second["text"] as string, /\[ukryto sekret\] end$/);
  assert.equal(second["cursor"], null);
  assert.doesNotMatch(JSON.stringify(desktop.received), /ghp_/);
  const past = (await result(desktop, desktop.call("s1", "read_page", "t1", 4_000_000_000)))["result"] as Record<string, unknown>;
  assert.equal(past["text"], "");
  assert.equal(past["cursor"], null);
});

const SHOT_PNG = Buffer.from("PNG-SENTINEL-UNMASKED-PIXELS").toString("base64");

function shotSnapshot(inputY: number, url = "https://example.com/page"): unknown {
  return {
    strings: [url, "#document", "BODY", "INPUT", "IFRAME", "DIV"],
    documents: [
      {
        documentURL: 0,
        nodes: { parentIndex: [-1, 0, 1, 1, 1], nodeType: [9, 1, 1, 1, 1], nodeName: [1, 2, 3, 4, 5] },
        layout: {
          nodeIndex: [1, 2, 3, 4],
          bounds: [
            [0, 0, 100, 50],
            [10, inputY, 20, 10],
            [50, 20, 30, 20],
            [0, 0, 100, 50],
          ],
        },
      },
    ],
  };
}

function metrics(pageY = 0): unknown {
  return {
    layoutViewport: { pageX: 0, pageY, clientWidth: 100, clientHeight: 50 },
    cssLayoutViewport: { pageX: 0, pageY, clientWidth: 100, clientHeight: 50 },
    cssVisualViewport: { offsetX: 0, offsetY: 0, pageX: 0, pageY, clientWidth: 100, clientHeight: 50, scale: 1, zoom: 1 },
  };
}

async function screenshotSetup(): Promise<FakeDesktop> {
  const desktop = await sessionWithTabs();
  let snapshotCount = 0;
  fake.cdp.set("DOMSnapshot.captureSnapshot", () => shotSnapshot(++snapshotCount === 1 ? 10 : 15));
  fake.cdp.set("Page.getLayoutMetrics", () => metrics());
  fake.cdp.set("Page.captureScreenshot", () => ({ data: SHOT_PNG }));
  return desktop;
}

function shotCalls(): { method: string; params: unknown; sessionId: string | null }[] {
  const from = fake.cdpCalls.findIndex((c) => c.method === "Page.getLayoutMetrics");
  return fake.cdpCalls.slice(from).map((c) => ({ method: c.method, params: c.params, sessionId: c.sessionId ?? null }));
}

test("screenshot captures the visible viewport between two snapshots and returns it with fields and frames painted", async () => {
  const desktop = await screenshotSetup();
  const res = await result(desktop, desktop.call("s1", "screenshot", "t1"));
  assert.deepEqual(res, {
    result: {
      tab: "t1",
      origin: "https://example.com",
      image: Buffer.from(FAKE_JPEG).toString("base64url"),
      width: 100,
      height: 50,
      masked: 3,
    },
    error: null,
  });
  const clip = { x: 0, y: 0, width: 100, height: 50, scale: 1 };
  assert.deepEqual(shotCalls(), [
    { method: "Page.getLayoutMetrics", params: {}, sessionId: null },
    { method: "DOMSnapshot.captureSnapshot", params: { computedStyles: [] }, sessionId: null },
    { method: "Page.getFrameTree", params: {}, sessionId: null },
    {
      method: "Page.captureScreenshot",
      params: { format: "png", fromSurface: true, captureBeyondViewport: false, clip },
      sessionId: null,
    },
    { method: "DOMSnapshot.captureSnapshot", params: { computedStyles: [] }, sessionId: null },
    { method: "Page.getFrameTree", params: {}, sessionId: null },
    { method: "Page.getLayoutMetrics", params: {}, sessionId: null },
  ]);
  const arm = fake.cdpCalls.filter((c) => c.method === "Target.setAutoAttach").map((c) => c.params["autoAttach"]);
  assert.deepEqual(arm, [false, true]);
  assert.deepEqual(canvas.events, ["decode", "paint", "encode"]);
  assert.equal(Buffer.from(canvas.decoded[0] ?? []).toString(), "PNG-SENTINEL-UNMASKED-PIXELS");
  assert.deepEqual(canvas.painted[0], [
    { x: 6, y: 6, width: 28, height: 18 },
    { x: 46, y: 16, width: 38, height: 28 },
    { x: 6, y: 11, width: 28, height: 18 },
  ]);
  assert.deepEqual(canvas.qualities, [0.7]);
  assert.doesNotMatch(JSON.stringify(desktop.received), /PNG-SENTINEL|UE5HLVNFTlRJTkVM/);
});

test("screenshot of a tab that is not active or sits in a minimised window gives TAB_NOT_VISIBLE, also when it changes during the capture", async () => {
  const desktop = await screenshotSetup();
  const before = fake.cdpCalls.length;
  const tab8 = fake.tabs.get(8);
  assert.ok(tab8 !== undefined && !tab8.active);
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t2")), { result: null, error: "TAB_NOT_VISIBLE" });
  fake.windows.set(1, { id: 1, state: "minimized" });
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), { result: null, error: "TAB_NOT_VISIBLE" });
  assert.equal(fake.cdpCalls.length, before);
  fake.windows.set(1, { id: 1, state: "maximized" });
  fake.cdp.set("Page.captureScreenshot", () => {
    const tab7 = fake.tabs.get(7);
    assert.ok(tab7 !== undefined);
    tab7.active = false;
    return { data: SHOT_PNG };
  });
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), { result: null, error: "TAB_NOT_VISIBLE" });
  assert.deepEqual(canvas.events, []);
});

test("a page that scrolls, navigates or fails during the capture gives CAPTURE_FAILED, a hung renderer TIMEOUT", async () => {
  controller = testController({ cdpTimeoutMs: 50 });
  const desktop = await screenshotSetup();
  let metricsCount = 0;
  fake.cdp.set("Page.getLayoutMetrics", () => metrics(++metricsCount % 2 === 0 ? 40 : 0));
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), { result: null, error: "CAPTURE_FAILED" });
  fake.cdp.set("Page.getLayoutMetrics", () => metrics());
  let snapshots = 0;
  fake.cdp.set("DOMSnapshot.captureSnapshot", () =>
    shotSnapshot(10, ++snapshots % 2 === 1 ? "https://example.com/" : "https://other.example/"),
  );
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), { result: null, error: "CAPTURE_FAILED" });
  fake.cdp.set("DOMSnapshot.captureSnapshot", () => shotSnapshot(10));
  fake.cdp.set("Page.captureScreenshot", () => {
    throw new Error(JSON.stringify({ code: -32000, message: "Unable to capture screenshot" }));
  });
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), { result: null, error: "CAPTURE_FAILED" });
  fake.cdp.set("Page.captureScreenshot", () => ({ data: "not base64 !" }));
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), { result: null, error: "CAPTURE_FAILED" });
  fake.cdp.set("Page.getLayoutMetrics", () => ({ cssVisualViewport: { pageX: 0, pageY: 0, clientWidth: 0, clientHeight: 50 } }));
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), { result: null, error: "CAPTURE_FAILED" });
  fake.cdp.set("Page.getLayoutMetrics", () => metrics());
  fake.cdp.set("Page.captureScreenshot", () => new Promise(() => undefined));
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), { result: null, error: "TIMEOUT" });
  assert.deepEqual(canvas.events, []);
  assert.equal(status().state, "ready");
});

test("a redaction that fails at any step gives REDACTION_FAILED and sends no image", async () => {
  const desktop = await screenshotSetup();
  for (const step of ["decode", "paint", "encode"] as const) {
    canvas.fail = step;
    canvas.events.length = 0;
    assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), { result: null, error: "REDACTION_FAILED" }, step);
    assert.ok(!canvas.events.includes("encode") || step === "encode", step);
  }
  canvas.fail = null;
  canvas.output = Uint8Array.from([0x89, 0x50, 0x4e, 0x47]);
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), { result: null, error: "REDACTION_FAILED" });
  assert.doesNotMatch(JSON.stringify(desktop.received), /"image"/);
});

test("a screenshot over the 8 MiB frame limit gives CAPTURE_FAILED and the connection stays", async () => {
  const desktop = await screenshotSetup();
  const big = new Uint8Array(6_400_000);
  big.set(FAKE_JPEG);
  canvas.output = big;
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), { result: null, error: "CAPTURE_FAILED" });
  assert.equal(status().state, "ready");
});

test("screenshot of a tab outside the session gives TAB_NOT_IN_SESSION without touching Chrome", async () => {
  const desktop = await screenshotSetup();
  const before = fake.cdpCalls.length;
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t9")), { result: null, error: "TAB_NOT_IN_SESSION" });
  assert.equal(fake.cdpCalls.length, before);
});

type ShotNode = [string, [number, number, number, number], number];

function frameShot(url: string, frameId: string, nodes: ShotNode[], [scrollX, scrollY] = [0, 0]): unknown {
  const strings = [url, frameId, "#document", ...nodes.map(([name]) => name)];
  return {
    strings,
    documents: [
      {
        documentURL: 0,
        frameId: 1,
        scrollOffsetX: scrollX,
        scrollOffsetY: scrollY,
        nodes: {
          parentIndex: [-1, ...nodes.map(() => 0)],
          nodeType: [9, ...nodes.map(() => 1)],
          nodeName: [2, ...nodes.map((_, i) => i + 3)],
          backendNodeId: [0, ...nodes.map(([, , id]) => id)],
          attributes: [[], ...nodes.map(() => [])],
        },
        layout: { nodeIndex: nodes.map((_, i) => i + 1), bounds: nodes.map(([, box]) => box) },
      },
    ],
  };
}

function borderBox(x: number, y: number, width: number, height: number, edge = 2): unknown {
  const quad = (l: number, t: number, w: number, h: number) => [l, t, l + w, t, l + w, t + h, l, t + h];
  return { model: { border: quad(x, y, width, height), content: quad(x + edge, y + edge, width - 2 * edge, height - 2 * edge), width, height } };
}

const SHOT_PAGE_INPUT = { x: 6, y: 6, width: 28, height: 18 };
const SHOT_WHOLE_FRAME = { x: 36, y: 6, width: 58, height: 38 };
const SHOT_FRAME_INPUT = { x: 43, y: 13, width: 18, height: 13 };

async function frameShotSetup(level: "view" | "browse" | "act" = "act", denied: string[] = [], capabilities: string[] = []): Promise<FakeDesktop> {
  const desktop = level === "act" ? await actSession(true, capabilities) : await browseSession({ level, sites: BROWSE.sites }, capabilities);
  const state = session();
  assert.ok(state !== null);
  fake.session.data.set("session", { ...state, denied });
  fake.snapshots.set(7, frameShot("https://example.com/page", "MAIN", [["INPUT", [10, 10, 20, 10], 1], ["IFRAME", [40, 10, 50, 30], 50]]));
  fake.frameTargets.set(7, [childFrame("S1", "https://docs.example.org/frame")]);
  fake.sessionSnapshots.set("S1", frameShot("https://docs.example.org/frame", "T-S1", [["INPUT", [5, 5, 10, 5], 7], ["DIV", [0, 0, 46, 26], 8]]));
  fake.cdp.set("Page.getLayoutMetrics", () => metrics());
  fake.cdp.set("Page.captureScreenshot", () => ({ data: SHOT_PNG }));
  fake.cdp.set("DOM.getFrameOwner", (call) => (call.sessionId === undefined && call.params["frameId"] === "T-S1" ? { backendNodeId: 50 } : {}));
  fake.cdp.set("DOM.getBoxModel", (call) => (call.params["backendNodeId"] === 50 ? borderBox(40, 10, 50, 30) : {}));
  return desktop;
}

function ownerCalls(): { method: string; params: unknown; sessionId: string | null }[] {
  return fake.cdpCalls.filter((c) => c.method.startsWith("DOM.")).map((c) => ({ method: c.method, params: c.params, sessionId: c.sessionId ?? null }));
}

test("a screenshot leaves a frame the read rule allows unpainted and paints its form fields where the frame shows them", async () => {
  const desktop = await frameShotSetup();
  const res = await result(desktop, desktop.call("s1", "screenshot", "t1"));
  assert.equal((res["result"] as Record<string, unknown>)["masked"], 2);
  assert.deepEqual(canvas.painted[0], [SHOT_PAGE_INPUT, SHOT_FRAME_INPUT]);
  const owner = [
    { method: "DOM.getFrameOwner", params: { frameId: "T-S1" }, sessionId: null },
    { method: "DOM.getBoxModel", params: { backendNodeId: 50 }, sessionId: null },
  ];
  assert.deepEqual(ownerCalls(), [...owner, ...owner]);
  assert.deepEqual(
    fake.cdpCalls.filter((c) => c.method === "DOMSnapshot.captureSnapshot").map((c) => c.sessionId ?? null),
    [null, "S1", null, "S1"],
  );
});

test("a screenshot paints a frame whole when the person declined its site or Chrome marks it an ad, and asks nothing about it", async () => {
  const declined = await frameShotSetup("act", ["https://docs.example.org"]);
  await result(declined, declined.call("s1", "screenshot", "t1"));
  assert.deepEqual(canvas.painted[0], [SHOT_PAGE_INPUT, SHOT_WHOLE_FRAME]);
  assert.deepEqual(ownerCalls(), []);

  fake.session.data.set("session", { ...session(), denied: [] });
  fake.frameTrees.set("S1", { frameTree: { frame: { id: "T-S1", adFrameStatus: { adFrameType: "root" } } } });
  canvas.painted.length = 0;
  await result(declined, declined.call("s1", "screenshot", "t1"));
  assert.deepEqual(canvas.painted[0], [SHOT_PAGE_INPUT, SHOT_WHOLE_FRAME]);
  assert.deepEqual(ownerCalls(), []);
});

for (const level of ["view", "browse"] as const) {
  test(`a screenshot in a ${level} session leaves an allowed frame unpainted like one at the act level`, async () => {
    const desktop = await frameShotSetup(level);
    const res = await result(desktop, desktop.call("s1", "screenshot", "t1"));
    assert.equal((res["result"] as Record<string, unknown>)["masked"], 2);
    assert.deepEqual(canvas.painted[0], [SHOT_PAGE_INPUT, SHOT_FRAME_INPUT]);
    const owner = [
      { method: "DOM.getFrameOwner", params: { frameId: "T-S1" }, sessionId: null },
      { method: "DOM.getBoxModel", params: { backendNodeId: 50 }, sessionId: null },
    ];
    assert.deepEqual(ownerCalls(), [...owner, ...owner]);
  });
}

test("a screenshot paints an allowed frame whole when its owner or its box cannot be read", async () => {
  const desktop = await frameShotSetup();
  fake.cdpErrors.set("7:DOM.getFrameOwner", { code: -32000, message: "Frame with given id does not belong to the target." });
  await result(desktop, desktop.call("s1", "screenshot", "t1"));
  assert.deepEqual(canvas.painted[0], [SHOT_PAGE_INPUT, SHOT_WHOLE_FRAME]);
  fake.cdpErrors.delete("7:DOM.getFrameOwner");
  fake.cdp.set("DOM.getBoxModel", () => ({ model: null }));
  await result(desktop, desktop.call("s1", "screenshot", "t1"));
  assert.deepEqual(canvas.painted[1], [SHOT_PAGE_INPUT, SHOT_WHOLE_FRAME]);
});

test("a screenshot of a page whose frame session is on a credential page gives USER_STEP", async () => {
  const desktop = await frameShotSetup();
  fake.frameTargets.set(7, [childFrame("S1", "https://github.com/settings/tokens")]);
  fake.sessionSnapshots.set("S1", frameShot("https://github.com/settings/tokens", "T-S1", []));
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), { result: null, error: "USER_STEP" });
  assert.deepEqual(canvas.events, []);
});

test("DOM events with page content reach no console call, no frame to Desktop and no storage write", async () => {
  const sentinel = "SENTINEL-SECRET-" + "q".repeat(12);
  const logged: unknown[][] = [];
  const methods = ["log", "info", "warn", "error", "debug", "trace"] as const;
  const originals = methods.map((m) => console[m]);
  for (const m of methods) {
    console[m] = (...args: unknown[]) => void logged.push(args);
  }
  const written: unknown[] = [];
  fake.session.onChanged.addListener((items) => written.push(structuredClone(items)));
  fake.local.onChanged.addListener((items) => written.push(structuredClone(items)));
  try {
    const desktop = await sessionWithTabs();
    fake.snapshots.set(7, snapshotSample);
    fake.frameTargets.set(7, [childFrame("S1", `https://down.example/${sentinel}`)]);
    fake.cdpErrors.set("S1:DOMSnapshot.captureSnapshot", { code: -32000, message: sentinel });
    const node = { nodeId: 5, backendNodeId: 9, nodeName: "#text", nodeValue: sentinel };
    const events: [string, Record<string, unknown>][] = [
      ["DOM.childNodeInserted", { parentNodeId: 1, previousNodeId: 0, node }],
      ["DOM.setChildNodes", { parentId: 1, nodes: [node] }],
      ["DOM.characterDataModified", { nodeId: 5, characterData: sentinel }],
      ["DOM.attributeModified", { nodeId: 5, name: "value", value: sentinel }],
    ];
    for (const [method, params] of events) {
      fake.onEvent.fire({ tabId: 7 }, method, params);
      fake.onEvent.fire({ tabId: 7, sessionId: "S1" }, method, params);
    }
    const page = await result(desktop, desktop.call("s1", "read_page", "t1"));
    assert.equal(page["error"], null);
    for (const [method, params] of events) {
      fake.onEvent.fire({ tabId: 7 }, method, params);
    }
    await result(desktop, desktop.call("s1", "list_tabs", null));
    const everything = JSON.stringify([logged.map((args) => args.map(String)), desktop.received, written, [...fake.session.data], [...fake.local.data]]);
    assert.doesNotMatch(everything, new RegExp(sentinel));
  } finally {
    methods.forEach((m, i) => {
      console[m] = originals[i] as (typeof console)[typeof m];
    });
  }
});

test("a tab outside the session gives TAB_NOT_IN_SESSION and a wrong session gives NO_SESSION", async () => {
  const desktop = await sessionWithTabs();
  fake.addTab({ id: 9, url: "https://bank.example/", title: "Bank" });
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t9")), {
    result: null,
    error: "TAB_NOT_IN_SESSION",
  });
  assert.deepEqual(await result(desktop, desktop.call("s2", "list_tabs", null)), { result: null, error: "NO_SESSION" });
  assert.ok(!fake.cdpCalls.some((c) => c.tabId === 9));
});

test("a CDP command waits less than Desktop's OP_TIMEOUT (30 s)", () => {
  assert.ok(CDP_COMMAND_TIMEOUT_MS < 30_000);
});

test("read_page on a tab whose renderer does not answer gives TIMEOUT once, without a retry", async () => {
  controller = testController({ cdpTimeoutMs: 50 });
  const desktop = await sessionWithTabs();
  fake.hung.add(7);
  const before = fake.cdpCalls.length;
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), { result: null, error: "TIMEOUT" });
  assert.deepEqual(
    fake.cdpCalls.slice(before).map((c) => c.method),
    ["Target.setAutoAttach"],
  );
  assert.equal(status().state, "ready");
  fake.hung.delete(7);
  fake.cdp.set("DOMSnapshot.captureSnapshot", () => new Promise(() => undefined));
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), { result: null, error: "TIMEOUT" });
  assert.equal(fake.cdpCalls.filter((c) => c.method === "DOMSnapshot.captureSnapshot").length, 1);
  fake.cdp.delete("DOMSnapshot.captureSnapshot");
  fake.snapshots.set(7, snapshotSample);
  assert.equal((await result(desktop, desktop.call("s1", "read_page", "t1")))["error"], null);
});

test("session.close and pair.revoke are handled while an op waits for a tab", async () => {
  controller = testController({ cdpTimeoutMs: 2_000 });
  const desktop = await sessionWithTabs();
  fake.hung.add(7);
  const id = desktop.call("s1", "read_page", "t1");
  await waitFor(() => fake.cdpCalls.some((c) => c.tabId === 7 && c.method === "Target.setAutoAttach"));
  desktop.send("session.close", { reason: "closed" }, { session: "s1" });
  await waitFor(() => session() === null && fake.attached.size === 0, 1_000);
  desktop.send("pair.revoke", { pairing_id: [...desktop.pairings.keys()][0] });
  await waitFor(() => keyStore.key === null && controller.link?.isClosed === true, 1_000);
  assert.equal(desktop.results.has(id), false);
});

function gate(): { wait: Promise<void>; release: () => void } {
  let release = (): void => undefined;
  const wait = new Promise<void>((resolve) => {
    release = resolve;
  });
  return { wait, release };
}

async function openingOnHungAttach(): Promise<{ desktop: FakeDesktop; release: () => void }> {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true, url: "https://example.com/page", title: "Example page" });
  let release = (): void => undefined;
  fake.attachGates.set(
    7,
    new Promise<void>((resolve) => {
      release = resolve;
    }),
  );
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => session()?.id === "s1" && (fake.tabs.get(7)?.groupId ?? -1) !== -1);
  return { desktop, release };
}

test("pair.revoke is handled while session.open waits for a tab's debugger attach", async () => {
  const { desktop, release } = await openingOnHungAttach();
  try {
    desktop.send("session.close", { reason: "closed" }, { session: "s1" });
    desktop.send("pair.revoke", { pairing_id: [...desktop.pairings.keys()][0] });
    await waitFor(() => keyStore.key === null && controller.link?.isClosed === true, 1_000);
    assert.equal(status().state, "unpaired");
  } finally {
    release();
  }
  await waitFor(() => session() === null && !fake.attached.has(7) && fake.tabs.get(7)?.groupId === -1);
});

test("bye is handled while session.open waits for a tab's debugger attach", async () => {
  const { desktop, release } = await openingOnHungAttach();
  try {
    desktop.send("bye", { reason: "update" });
    await waitFor(() => controller.link?.isClosed === true && status().state === "update_desktop", 1_000);
  } finally {
    release();
  }
  await waitFor(() => session() === null && !fake.attached.has(7) && fake.tabs.get(7)?.groupId === -1);
});

test("session.close for a session still opening leaves no tab attached once the attach ends", async () => {
  const { desktop, release } = await openingOnHungAttach();
  desktop.send("session.close", { reason: "closed" }, { session: "s1" });
  const id = desktop.call("s1", "list_tabs", null);
  await new Promise((resolve) => setTimeout(resolve, 20));
  release();
  await waitFor(() => session() === null && !fake.attached.has(7) && fake.tabs.get(7)?.groupId === -1);
  assert.deepEqual(await result(desktop, id), { result: null, error: "NO_SESSION" });
  assert.equal(status().state, "ready");
});

test("op.call before any session gives NO_SESSION", async () => {
  const desktop = await pairedAndReady();
  assert.deepEqual(await result(desktop, desktop.call(null, "list_tabs", null)), { result: null, error: "NO_SESSION" });
});

test("closing, ungrouping or detaching a session tab reports it", async () => {
  const desktop = await sessionWithTabs();
  fake.closeTab(8);
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(desktop.events[2], { kind: "tab.removed", tab: "t2", origin: null, title: null, blocker: null });

  fake.addTab({ id: 10, url: "https://example.com/other", title: "Other" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 10, projectLabel: "speedwave" });
  await waitFor(() => desktop.events.length === 4);
  fake.setGroup(10, -1);
  await waitFor(() => desktop.events.length === 5);
  assert.deepEqual(desktop.events[4], { kind: "tab.removed", tab: "t3", origin: null, title: null, blocker: null });
  assert.ok(!fake.attached.has(10));

  fake.addTab({ id: 11, url: "https://example.com/third", title: "Third" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 11, projectLabel: "speedwave" });
  await waitFor(() => desktop.events.length === 6);
  fake.detachFromOutside(7, "replaced_with_devtools");
  await waitFor(() => desktop.events.length === 7);
  assert.deepEqual(desktop.events[6], {
    kind: "debugger.detached",
    tab: "t1",
    origin: "https://example.com",
    title: null,
    blocker: null,
  });
  assert.equal(fake.tabs.get(7)?.groupId, -1);
  assert.deepEqual(
    session()?.tabs.map((t) => t.ref),
    ["t4"],
  );
  assert.deepEqual(desktop.closes, []);
});

test("read_page on a page whose origin is longer than Desktop accepts gives TAB_UNAVAILABLE", async () => {
  const desktop = await sessionWithTabs();
  const longUrl = `https://${"a".repeat(293)}/page`;
  const snapshot = structuredClone(snapshotSample) as { strings: string[] };
  snapshot.strings[0] = longUrl;
  fake.snapshots.set(7, snapshot);
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), {
    result: null,
    error: "TAB_UNAVAILABLE",
  });
  assert.equal(desktop.events.length, 2);
  assert.equal(status().state, "ready");
  assert.equal(session()?.tabs[0]?.origin, "https://example.com");
});

test("a session tab that navigates to another origin leaves the session as an offered tab", async () => {
  const desktop = await sessionWithTabs();
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  const groupId = tab.groupId;
  tab.url = "https://login.example.net/sso?token=abc";
  fake.onUpdated.fire(7, { status: "complete" });
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(desktop.events[2], { kind: "tab.removed", tab: "t1", origin: null, title: null, blocker: null });
  assert.ok(!fake.attached.has(7));
  assert.equal(tab.groupId, -1);
  assert.equal(fake.tabs.get(8)?.groupId, groupId);
  assert.deepEqual(session()?.offered, [{ tabId: 7, origin: "https://login.example.net" }]);
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), {
    result: null,
    error: "TAB_NOT_IN_SESSION",
  });
  assert.doesNotMatch(JSON.stringify(desktop.received), /token=abc/);

  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" }), { ok: true, detail: "added" });
  await waitFor(() => desktop.events.length === 4);
  assert.deepEqual(desktop.events[3], {
    kind: "tab.added",
    tab: "t3",
    origin: "https://login.example.net",
    title: "Example page",
    blocker: null,
  });
  assert.deepEqual(session()?.offered, []);
});

const BROWSE = { level: "browse", sites: { mode: "list", rules: ["https://example.com", "*.example.org"] } } as const;

async function browseSession(policy: SessionPolicy = BROWSE, capabilities: string[] = []): Promise<FakeDesktop> {
  const desktop = await pairedAndReady({ capabilities });
  fake.addTab({ id: 7, active: true, url: "https://example.com/page", title: "Example page" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave", null, policy);
  await waitFor(() => desktop.events.length === 1);
  return desktop;
}

async function sessionWithDocsFrame(denied: string[] = []): Promise<FakeDesktop> {
  const desktop = await browseSession();
  const state = session();
  assert.ok(state !== null);
  fake.session.data.set("session", { ...state, denied });
  const frame = structuredClone(fixture("snapshot-foreign")) as { strings: string[] };
  frame.strings[0] = "https://docs.example.org/frame";
  frame.strings[7] = "Docs frame text";
  fake.snapshots.set(7, snapshotSample);
  fake.frameTargets.set(7, [childFrame("S1", "https://docs.example.org/frame")]);
  fake.sessionSnapshots.set("S1", frame);
  return desktop;
}

const SAMPLE_TEXT = "# Visible heading\nParagraph with spaces\n[Frame 1: https://example.com]\nSame-origin frame text";

test("read_page skips a frame of an allowed origin declined in this session", async () => {
  const desktop = await sessionWithDocsFrame(["https://docs.example.org"]);
  const res = await result(desktop, desktop.call("s1", "read_page", "t1"));
  assert.equal((res["result"] as Record<string, unknown>)["text"], SAMPLE_TEXT);
  assert.deepEqual((res["result"] as Record<string, unknown>)["skipped_frames"], [
    { origin: "https://ads.other.example", reason: "origin_not_allowed" },
    { origin: "https://docs.example.org", reason: "origin_not_allowed" },
  ]);
  assert.deepEqual(session()?.consents, []);
});

test("read_page reads a frame of an allowed origin without a confirmation in Chrome", async () => {
  const desktop = await sessionWithDocsFrame();
  const res = await result(desktop, desktop.call("s1", "read_page", "t1"));
  assert.equal((res["result"] as Record<string, unknown>)["text"], `${SAMPLE_TEXT}\n[Frame 2: https://docs.example.org]\nDocs frame text`);
  assert.deepEqual((res["result"] as Record<string, unknown>)["skipped_frames"], [
    { origin: "https://ads.other.example", reason: "origin_not_allowed" },
  ]);
});

test("in a browse session a tab a page script moves to an allowed origin stays without a prompt; any other origin is offered", async () => {
  const desktop = await browseSession();
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.url = "https://docs.example.org/start";
  fake.onUpdated.fire(7, { status: "loading" });
  await waitFor(() => session()?.tabs[0]?.origin === "https://docs.example.org");
  assert.equal(session()?.tabs[0]?.heldOrigin, null);
  assert.ok(fake.attached.has(7));
  assert.deepEqual(session()?.consents, []);
  assert.equal(fake.badge, "");
  await waitFor(() => desktop.events.length === 2);
  assert.deepEqual(events(desktop, 1), [["nav.navigated", "t1"]]);

  tab.url = "https://accounts.example.org.evil.test/";
  fake.onUpdated.fire(7, { status: "complete" });
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(desktop.events[2], { kind: "tab.removed", tab: "t1", origin: null, title: null, blocker: null });
  await waitFor(() => session() === null);
});

function moveByPage(tabId: number, url: string): Promise<void> {
  const tab = fake.tabs.get(tabId);
  assert.ok(tab !== undefined);
  tab.url = url;
  tab.title = "Title the page script set";
  fake.snapshots.set(tabId, snapshotOf(url));
  fake.onUpdated.fire(tabId, { status: "complete" });
  const origin = new URL(url).origin;
  return waitFor(() => session()?.tabs.some((t) => t.tabId === tabId && (t.heldOrigin === origin || t.origin === origin)) === true);
}

async function movedByPage(declined = true): Promise<FakeDesktop> {
  const desktop = await browseSession();
  if (declined) {
    decline("https://docs.example.org");
  }
  fake.cdp.set("Page.getLayoutMetrics", () => metrics());
  await moveByPage(7, "https://docs.example.org/start");
  fake.cdpCalls.length = 0;
  return desktop;
}

function decline(origin: string): void {
  const state = session();
  assert.ok(state !== null);
  fake.session.data.set("session", { ...state, denied: [...state.denied, origin] });
}

function touchedPage(): string[] {
  return fake.cdpCalls
    .map((c) => c.method)
    .filter((m) => m === "DOMSnapshot.captureSnapshot" || m === "Input.dispatchMouseEvent" || m === "Page.captureScreenshot");
}

test("list_tabs gives the last confirmed title and origin of a held tab, never the page's", async () => {
  const desktop = await movedByPage();
  const listed = async (): Promise<unknown> => (await result(desktop, desktop.call("s1", "list_tabs", null)))["result"];
  const before = { tabs: [{ tab: "t1", title: "Example page", origin: "https://example.com" }] };
  assert.deepEqual(await listed(), before);
  await result(desktop, desktop.call("s1", "read_page", "t1"));
  assert.deepEqual(await listed(), before);
  assert.doesNotMatch(JSON.stringify(desktop.received), /Title the page script set/);
});

test("a tab a page script moved to an allowed origin declined in this session stays held and answers CONSENT_DENIED", async () => {
  const desktop = await movedByPage();
  assert.equal(session()?.tabs[0]?.heldOrigin, "https://docs.example.org");
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), { result: null, error: "CONSENT_DENIED" });
  assert.deepEqual(await result(desktop, desktop.call("s1", "scroll", "t1", null, { direction: "down" })), {
    result: null,
    error: "CONSENT_DENIED",
  });
  assert.deepEqual(touchedPage(), []);
  assert.deepEqual(session()?.consents, []);
  assert.deepEqual(session()?.offered, []);

  await moveByPage(7, "https://example.com/page");
  await waitFor(() => session()?.tabs[0]?.heldOrigin === null);
  assert.equal((await result(desktop, desktop.call("s1", "read_page", "t1")))["error"], null);

  await moveByPage(7, "https://docs.example.org/again");
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), { result: null, error: "CONSENT_DENIED" });
  assert.deepEqual(session()?.consents, []);
  assert.equal(fake.badge, "");
});

test("a tab a page script moved to an allowed origin reports nav.navigated and is read without a prompt", async () => {
  const desktop = await movedByPage(false);
  await waitFor(() => desktop.events.length === 2);
  assert.deepEqual(events(desktop, 1), [["nav.navigated", "t1"]]);
  assert.equal(session()?.tabs[0]?.origin, "https://docs.example.org");
  assert.deepEqual(session()?.consents, []);
  assert.equal(fake.badge, "");
  assert.equal((await result(desktop, desktop.call("s1", "read_page", "t1")))["error"], null);
});

test("a held tab takes close_tab and navigate to an address, not open_tab or navigate to a link", async () => {
    const desktop = await linkedSession();
    const opened = await follow(desktop, "e103", "open_tab");
    assert.equal(opened["error"], null);
    const agentTab = session()?.tabs.find((t) => t.ref === "t2")?.tabId;
    assert.ok(agentTab !== undefined);
    decline("https://docs.example.org");
    await moveByPage(7, "https://docs.example.org/start");
    await moveByPage(agentTab, "https://docs.example.org/other");
    const refusal = "CONSENT_DENIED";
    fake.cdpCalls.length = 0;
    const created = fake.createdTabs.length;
    assert.deepEqual(await follow(desktop, "e103", "open_tab"), { result: null, error: refusal });
    assert.deepEqual(await follow(desktop, "e103"), { result: null, error: refusal });
    assert.deepEqual(fake.cdpCalls.map((c) => c.method).filter((m) => m !== "Target.getTargetInfo"), []);
    assert.equal(fake.createdTabs.length, created);

    assert.deepEqual(await result(desktop, desktop.call("s1", "close_tab", "t2")), { result: { tab: "t2" }, error: null });
    await waitFor(() => !fake.tabs.has(agentTab));
    assert.deepEqual(await open(desktop, "https://example.com/next"), { result: { tab: "t1", origin: "https://example.com" }, error: null });
    assert.equal(session()?.tabs[0]?.heldOrigin, null);
    fake.snapshots.set(7, snapshotOf("https://example.com/next"));
    assert.equal((await result(desktop, desktop.call("s1", "read_page", "t1")))["error"], null);
  });

for (const level of ["view", "browse"] as const) {
  test(`in a ${level} session a tab that moves to a denied host under an allowed wildcard is offered and cannot be added again`, async () => {
    const desktop = await browseSession({ level, sites: { mode: "list", rules: ["*.google.com"] } });
    fake.addTab({ id: 8, url: "https://docs.google.com/d", title: "Doc" });
    await controller.handlePanelRequest({ cmd: "add_tab", tabId: 8 });
    await waitFor(() => desktop.events.length === 2);
    const docs = fake.tabs.get(8);
    assert.ok(docs !== undefined);
    docs.url = "https://accounts.google.com/signin";
    fake.onUpdated.fire(8, { status: "complete" });
    await waitFor(() => desktop.events.length === 3);
    assert.equal(desktop.events[2]?.["kind"], "tab.removed");
    assert.deepEqual(session()?.offered, [{ tabId: 8, origin: "https://accounts.google.com" }]);
    await assert.rejects(controller.handlePanelRequest({ cmd: "add_tab", tabId: 8 }), /cannot be added to a session/);
    assert.equal(desktop.events.length, 3);
  });
}

test("Allow in the panel adds the site, sends site.approved and clears the ? badge; Deny keeps it from the session", async () => {
  const desktop = await browseSession({ level: "browse", sites: { mode: "ask", rules: [] } });
  assert.equal(await checkTarget("https://new.example/a", null), "CONSENT_PENDING");
  assert.equal(await checkTarget("https://other.example/b", null), "CONSENT_PENDING");
  assert.equal(fake.badge, "?");
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "consent", origin: "https://new.example", address: null, allow: true }), {
    ok: true,
    detail: "allowed",
  });
  await waitFor(() => desktop.events.length === 2);
  assert.deepEqual(desktop.events[1], { kind: "site.approved", tab: null, origin: "https://new.example", title: null, blocker: null });
  assert.deepEqual(session()?.sites.rules, ["https://new.example"]);
  assert.equal(fake.local.data.has("confirmed_origins"), false);
  assert.equal(fake.badge, "?");
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "consent", origin: "https://other.example", address: null, allow: false }), {
    ok: true,
    detail: "denied",
  });
  assert.deepEqual(session()?.denied, ["https://other.example"]);
  assert.deepEqual(session()?.consents, []);
  assert.equal(fake.badge, "");
  assert.equal(desktop.events.length, 2, "a Desktop that sent no session.pages gets no site.denied");
  desktop.policy("s1", { level: "browse", sites: { mode: "ask", rules: [] } });
  await waitFor(() => session()?.sites.rules.length === 0);
});

test("the session keeps the consent mode Desktop sends and a session.policy changes it", async () => {
  const desktop = await browseSession({ level: "act", sites: { mode: "list", rules: [] }, consent: "relaxed" });
  assert.equal(session()?.consent, "relaxed");
  desktop.policy("s1", { level: "act", sites: { mode: "list", rules: [] }, consent: "ask" });
  await waitFor(() => session()?.consent === "ask");
});

test("ask mode: a session.policy without an approved site takes the site back and the panel says so", async () => {
  const desktop = await browseSession({ level: "browse", sites: { mode: "ask", rules: [] } });
  for (const origin of ["https://new.example", "https://kept.example"]) {
    assert.equal(await checkTarget(`${origin}/a`, null), "CONSENT_PENDING");
    await controller.handlePanelRequest({ cmd: "consent", origin, address: null, allow: true });
  }
  await waitFor(() => desktop.events.filter((e) => e["kind"] === "site.approved").length === 2);
  desktop.policy("s1", { level: "browse", sites: { mode: "ask", rules: ["https://kept.example"] } });
  await waitFor(() => session()?.sites.rules.length === 1);
  assert.deepEqual(session()?.sitesNotAdded, ["https://new.example"]);
  assert.equal(await checkTarget("https://new.example/b", null), "CONSENT_PENDING");
  desktop.policy("s1", { level: "browse", sites: { mode: "ask", rules: ["https://kept.example", "https://new.example"] } });
  await waitFor(() => session()?.sites.rules.length === 2);
  assert.deepEqual(session()?.sitesNotAdded, []);
  assert.equal(fake.local.data.has("confirmed_origins"), false);
});

test("a session.policy that drops a site takes the session tab on it out of the session and read_page on it gives TAB_NOT_IN_SESSION", async () => {
  const desktop = await browseSession();
  fake.addTab({ id: 8, url: "https://docs.example.org/x", title: "Docs" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 8 });
  await waitFor(() => desktop.events.length === 2);
  desktop.policy("s1", { level: "browse", sites: { mode: "list", rules: ["https://example.com"] } });
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(desktop.events[2], { kind: "tab.removed", tab: "t2", origin: null, title: null, blocker: null });
  assert.ok(!fake.attached.has(8));
  assert.equal(fake.tabs.get(8)?.groupId, -1);
  assert.deepEqual(session()?.offered, [{ tabId: 8, origin: "https://docs.example.org" }]);
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t2")), { result: null, error: "TAB_NOT_IN_SESSION" });
  assert.deepEqual(session()?.tabs.map((t) => t.ref), ["t1"]);
});

test("a session.policy that only changes the level, or drops a site no tab is on, keeps a tab on a site that was never in the rules", async () => {
  const desktop = await browseSession();
  fake.addTab({ id: 8, url: "http://localhost:8080/a", title: "Local" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 8 });
  await waitFor(() => desktop.events.length === 2);
  desktop.policy("s1", { level: "view", sites: BROWSE.sites });
  await waitFor(() => session()?.level === "view");
  desktop.policy("s1", { level: "view", sites: { mode: "list", rules: ["https://example.com"] } });
  await waitFor(() => session()?.sites.rules.length === 1);
  await serialized(async () => undefined);
  assert.equal(desktop.events.length, 2);
  assert.deepEqual(session()?.tabs.map((t) => t.ref), ["t1", "t2"]);
  assert.ok(fake.attached.has(7) && fake.attached.has(8));
});

for (const [dropped, rules] of [
  ["the site it is held on", ["https://example.com"]],
  ["the site it was confirmed on", ["*.example.org"]],
] as const) {
  test(`a session.policy that drops ${dropped} takes a held tab out of the session`, async () => {
    const desktop = await movedByPage();
    desktop.policy("s1", { level: "browse", sites: { mode: "list", rules: [...rules] } });
    await waitFor(() => desktop.events.length === 2);
    assert.deepEqual(desktop.events[1], { kind: "tab.removed", tab: "t1", origin: null, title: null, blocker: null });
    assert.ok(!fake.attached.has(7));
    await waitFor(() => session() === null);
    assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), { result: null, error: "NO_SESSION" });
  });
}

test("read_page records the link ids of the tab's snapshot and a new document clears them", async () => {
  const desktop = await sessionWithTabs();
  fake.snapshots.set(7, fixture("snapshot-page"));
  await result(desktop, desktop.call("s1", "read_page", "t1"));
  assert.deepEqual(session()?.tabs[0]?.links, [101, 103]);
  fake.onUpdated.fire(7, { status: "loading" });
  await waitFor(() => session()?.tabs[0]?.links.length === 0);
});

for (const level of ["view", "browse"] as const) {
  test(`read_page in a ${level} session also reads frames of origins the sites policy allows`, async () => {
    const rules = ["https://example.com", "https://sub.example.com"];
    const desktop = await browseSession({ level, sites: { mode: "list", rules } });
    fake.snapshots.set(7, fixture("snapshot-page"));
    const res = await result(desktop, desktop.call("s1", "read_page", "t1"));
    const read = res["result"] as { text: string; skipped_frames: unknown[] };
    assert.match(read.text, /\[Frame 2: https:\/\/sub\.example\.com\]/);
    assert.ok(!read.skipped_frames.some((f) => JSON.stringify(f).includes("sub.example.com")));
  });
}

function snapshotOf(url: string): unknown {
  const snapshot = structuredClone(snapshotSample) as { strings: string[] };
  snapshot.strings[0] = url;
  return snapshot;
}

test("read_page on a document of another origin refuses the read and the tab leaves the session as offered", async () => {
  const desktop = await sessionWithTabs();
  fake.snapshots.set(7, snapshotOf("https://login.example.net/sso?token=abc"));
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), {
    result: null,
    error: "TAB_NOT_IN_SESSION",
  });
  assert.deepEqual(desktop.events[2], { kind: "tab.removed", tab: "t1", origin: null, title: null, blocker: null });
  assert.deepEqual(session()?.offered, [{ tabId: 7, origin: "https://login.example.net" }]);
  assert.ok(!fake.attached.has(7));
  assert.equal(fake.tabs.get(7)?.groupId, -1);
  assert.doesNotMatch(JSON.stringify(desktop.received), /token=abc|Visible/);
});

test("read_page and screenshot of a credential page give USER_STEP and carry no page content", async () => {
  const desktop = await sessionWithTabs();
  fake.snapshots.set(7, snapshotOf("https://example.com/-/user_settings/personal_access_tokens"));
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), { result: null, error: "USER_STEP" });
  fake.cdp.set("Page.getLayoutMetrics", () => metrics());
  fake.cdp.set("Page.captureScreenshot", () => ({ data: SHOT_PNG }));
  fake.cdp.set("DOMSnapshot.captureSnapshot", () => shotSnapshot(10, "https://example.com/oauth/authorize"));
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), { result: null, error: "USER_STEP" });
  assert.doesNotMatch(JSON.stringify(desktop.received), /Visible|image/);
  assert.equal(session()?.tabs.length, 2);
});

test("a credential page that only a child frame session shows makes read_page give USER_STEP", async () => {
  const desktop = await sessionWithTabs();
  fake.snapshots.set(7, fixture("snapshot-page"));
  fake.frameTargets.set(7, [childFrame("S1", "https://example.com/-/user_settings/ssh_keys")]);
  fake.sessionSnapshots.set("S1", fixture("snapshot-child"));
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), { result: null, error: "USER_STEP" });
  fake.frameTargets.set(7, [childFrame("S1", "https://example.com/embedded")]);
  fake.sessionSnapshots.set("S1", { strings: "not a list", documents: [] });
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), { result: null, error: "INTERNAL" });
  assert.doesNotMatch(JSON.stringify(desktop.received), /Visible/);
});

test("an act session refuses read_page with SESSION_BUSY until its first session.pages frame", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true, url: "https://example.com/page", title: "Example page" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave", null, { level: "act", sites: { mode: "list", rules: ["https://example.com"] } });
  await waitFor(() => desktop.events.length === 1);
  fake.snapshots.set(7, snapshotOf("https://example.com/page"));
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), { result: null, error: "SESSION_BUSY" });
  desktop.send("session.pages", { sensitive_pages: [], show_actions: true }, { session: "s1" });
  await waitFor(() => session()?.sensitivePages !== null);
  assert.equal((await result(desktop, desktop.call("s1", "read_page", "t1")))["error"], null);
});

test("session.pages makes the pages it names unreadable for the session it names, and a later one replaces the list and the show-actions switch", async () => {
  const desktop = await sessionWithTabs();
  fake.snapshots.set(7, snapshotOf("https://example.com/admin/users"));
  desktop.send("session.pages", { sensitive_pages: ["example.com/admin/*"], show_actions: true }, { session: "other" });
  desktop.send("session.pages", { sensitive_pages: ["example.com/admin/*"], show_actions: true }, { session: "s1" });
  await waitFor(() => session()?.sensitivePages?.length === 1);
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), { result: null, error: "USER_STEP" });
  fake.snapshots.set(7, snapshotOf("https://example.com/page"));
  assert.equal((await result(desktop, desktop.call("s1", "read_page", "t1")))["error"], null);
  assert.equal(session()?.showActions, true);
  desktop.send("session.pages", { sensitive_pages: [], show_actions: false }, { session: "s1" });
  await waitFor(() => session()?.sensitivePages?.length === 0);
  assert.equal(session()?.showActions, false);
  fake.snapshots.set(7, snapshotOf("https://example.com/admin/users"));
  assert.equal((await result(desktop, desktop.call("s1", "read_page", "t1")))["error"], null);
  assert.deepEqual(desktop.errors, []);
});

test("a screenshot of a document of another origin returns no image and the tab leaves the session as offered", async () => {
  const desktop = await screenshotSetup();
  fake.cdp.set("DOMSnapshot.captureSnapshot", () => shotSnapshot(10, "https://login.example.net/sso?token=abc"));
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), {
    result: null,
    error: "TAB_NOT_IN_SESSION",
  });
  assert.deepEqual(desktop.events[2], { kind: "tab.removed", tab: "t1", origin: null, title: null, blocker: null });
  assert.deepEqual(session()?.offered, [{ tabId: 7, origin: "https://login.example.net" }]);
  assert.doesNotMatch(JSON.stringify(desktop.received), /token=abc|_9j_/);
});

test("a navigation start to another origin removes the tab before the page completes", async () => {
  const desktop = await sessionWithTabs();
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.url = "https://other.example.net/";
  fake.onUpdated.fire(7, { status: "loading" });
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(events(desktop, 2), [["tab.removed", "t1"]]);
  assert.deepEqual(session()?.offered, [{ tabId: 7, origin: "https://other.example.net" }]);
});

test("a navigation whose origin cannot be read refuses reads until a describe confirms the origin", async () => {
  const desktop = await sessionWithTabs();
  fake.snapshots.set(7, snapshotSample);
  fake.failingMethods.add("Target.getTargetInfo");
  fake.onUpdated.fire(7, { status: "complete" });
  await waitFor(() => session()?.tabs[0]?.originUnconfirmed === true);
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), {
    result: null,
    error: "TAB_UNAVAILABLE",
  });
  assert.ok(!fake.cdpCalls.some((c) => c.method === "DOMSnapshot.captureSnapshot"));
  fake.failingMethods.delete("Target.getTargetInfo");
  assert.equal((await result(desktop, desktop.call("s1", "read_page", "t1")))["error"], null);
  assert.equal(session()?.tabs[0]?.originUnconfirmed, false);

  fake.failingMethods.add("Target.getTargetInfo");
  fake.onUpdated.fire(7, { status: "complete" });
  await waitFor(() => session()?.tabs[0]?.originUnconfirmed === true);
  fake.failingMethods.delete("Target.getTargetInfo");
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.url = "https://other.example.net/";
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), {
    result: null,
    error: "TAB_NOT_IN_SESSION",
  });
  assert.deepEqual(session()?.offered, [{ tabId: 7, origin: "https://other.example.net" }]);
  assert.equal(desktop.events.length, 3);
});

test("a later describe that confirms the origin keeps the tab after a failed one", async () => {
  const desktop = await sessionWithTabs();
  fake.failingMethods.add("Target.getTargetInfo");
  fake.onUpdated.fire(7, { status: "loading" });
  await waitFor(() => session()?.tabs[0]?.originUnconfirmed === true);
  fake.failingMethods.delete("Target.getTargetInfo");
  fake.onUpdated.fire(7, { status: "complete" });
  await waitFor(() => session()?.tabs[0]?.originUnconfirmed === false);
  assert.equal(desktop.events.length, 2);
});

test("a same-origin navigation keeps the tab and a navigation to a page without a web origin removes it", async () => {
  const desktop = await sessionWithTabs();
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.url = "https://example.com/next";
  fake.onUpdated.fire(7, { status: "complete" });
  await serialized(async () => undefined);
  assert.equal(desktop.events.length, 2);
  tab.url = `https://${"a".repeat(293)}/page`;
  fake.onUpdated.fire(7, { status: "complete" });
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(desktop.events[2], { kind: "tab.removed", tab: "t1", origin: null, title: null, blocker: null });
  assert.deepEqual(session()?.offered, [{ tabId: 7, origin: null }]);
});

function targetInfoReads(): number {
  return fake.cdpCalls.filter((c) => c.method === "Target.getTargetInfo" && c.sessionId === undefined && c.tabId === 7).length;
}

test("a navigation during which Chrome reports an empty address keeps the tab once the address is back", async () => {
  const desktop = await sessionWithTabs();
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.url = "";
  setTimeout(() => {
    tab.url = "https://example.com/next";
  }, 150);
  const before = targetInfoReads();
  fake.onUpdated.fire(7, { status: "complete" });
  await waitFor(() => targetInfoReads() > before + 1);
  await serialized(async () => undefined);
  assert.equal(desktop.events.length, 2);
  assert.deepEqual(session()?.tabs.map((t) => [t.tabId, t.origin]), [
    [7, "https://example.com"],
    [8, "https://docs.example.org"],
  ]);
  assert.deepEqual(session()?.offered, []);
});

test("an address that stays empty past the re-reads takes the tab out of the session as offered", async () => {
  const desktop = await sessionWithTabs();
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.url = "";
  const before = targetInfoReads();
  const started = Date.now();
  fake.onUpdated.fire(7, { status: "complete" });
  await waitFor(() => desktop.events.length === 3);
  assert.ok(Date.now() - started < 1_500, `the departure took ${Date.now() - started} ms`);
  assert.ok(targetInfoReads() - before > 2, String(targetInfoReads() - before));
  assert.deepEqual(desktop.events[2], { kind: "tab.removed", tab: "t1", origin: null, title: null, blocker: null });
  assert.deepEqual(session()?.offered, [{ tabId: 7, origin: null }]);
});

test("session.open and session.policy set the level and sites of the open session only", async () => {
  const desktop = await pairedAndReady();
  desktop.openSession("s1", "speedwave", null, { level: "browse", sites: { mode: "list", rules: ["https://example.com"] } });
  await waitFor(() => session() !== null);
  assert.equal(session()?.level, "browse");
  assert.deepEqual(session()?.sites, { mode: "list", rules: ["https://example.com"] });
  desktop.policy("s2", { level: "view", sites: { mode: "ask", rules: [] } });
  desktop.policy("s1", { level: "view", sites: { mode: "ask", rules: ["*.example.org"] } });
  await waitFor(() => session()?.level === "view");
  assert.deepEqual(session()?.sites, { mode: "ask", rules: ["*.example.org"] });
  assert.equal(desktop.port.connected, true);
});

test("Desktop's session.open without a pending tab opens an empty session the panel adds tabs to", async () => {
  const desktop = await pairedAndReady();
  desktop.openSession("s1", "speedwave");
  await waitFor(() => session()?.id === "s1");
  assert.deepEqual(session()?.tabs, []);
  assert.equal(desktop.sessionRequests, 0);
  fake.addTab({ id: 7, url: "https://example.com/", title: "Example" });
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" }), { ok: true, detail: "added" });
  await waitFor(() => desktop.events.length === 1);
  const groupId = fake.tabs.get(7)?.groupId ?? -1;
  assert.equal(fake.groupTitles.get(groupId), "Speedwave: speedwave");
  assert.equal(fake.groupColors.get(groupId), "blue");
  assert.equal(desktop.received.filter((f) => f.type === "event").at(-1)?.session, "s1");
});

test("End in the panel sends session.close ended and releases the tabs", async () => {
  const desktop = await sessionWithTabs();
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "end" }), { ok: true, detail: "ended" });
  await waitFor(() => desktop.closes.length === 1);
  assert.deepEqual(desktop.closes, [{ session: "s1", reason: "ended" }]);
  assert.equal(session(), null);
  assert.equal(fake.attached.size, 0);
  assert.equal(fake.tabs.get(7)?.groupId, -1);
  assert.equal(fake.tabs.get(8)?.groupId, -1);
  assert.deepEqual(await result(desktop, desktop.call("s1", "list_tabs", null)), { result: null, error: "NO_SESSION" });
});

test("End whose session.close cannot be sent reports the session as lost", async () => {
  await sessionWithTabs();
  const port = fake.nativeConnections.at(-1)?.extensionEnd;
  assert.ok(port !== undefined);
  port.connected = false;
  await controller.handlePanelRequest({ cmd: "end" });
  assert.equal(session(), null);
  assert.deepEqual(fake.session.data.get("lost_sessions"), ["s1"]);
});

test("the last tab leaving when session.close cannot be sent reports the session as lost", async () => {
  await sessionWithTabs();
  const port = fake.nativeConnections.at(-1)?.extensionEnd;
  assert.ok(port !== undefined);
  port.connected = false;
  fake.closeTab(7);
  fake.closeTab(8);
  await waitFor(() => session() === null);
  await settle();
  assert.deepEqual(fake.session.data.get("lost_sessions"), ["s1"]);
});

test("the last tab leaving ends the session with tabs_closed, an empty session stays when another tab closes", async () => {
  const desktop = await pairedAndReady();
  desktop.openSession("s1", "speedwave");
  await waitFor(() => session()?.id === "s1");
  fake.addTab({ id: 7, url: "https://example.com/", title: "Example" });
  fake.closeTab(7);
  await serialized(async () => undefined);
  assert.equal(session()?.id, "s1");

  fake.addTab({ id: 8, url: "https://example.com/", title: "Example" });
  fake.addTab({ id: 9, url: "https://example.org/", title: "Other" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 8, projectLabel: "speedwave" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 9, projectLabel: "speedwave" });
  fake.closeTab(8);
  await waitFor(() => desktop.events.length === 3);
  assert.equal(session()?.id, "s1");
  assert.deepEqual(desktop.closes, []);
  fake.closeTab(9);
  await waitFor(() => desktop.closes.length === 1);
  assert.deepEqual(desktop.events[3], { kind: "tab.removed", tab: "t2", origin: null, title: null, blocker: null });
  assert.deepEqual(desktop.closes, [{ session: "s1", reason: "tabs_closed" }]);
  assert.equal(session(), null);
});

async function sessionOnClock(clock: ManualClock): Promise<FakeDesktop> {
  controller = testController({ clock });
  return sessionWithTabs();
}

async function settle(): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 20));
  await serialized(async () => undefined);
}

test("a tab out of the session group leaves after 500 ms unless it is back in the group", async () => {
  const clock = new ManualClock();
  const desktop = await sessionOnClock(clock);
  const groupId = fake.tabs.get(7)?.groupId ?? -1;
  fake.setGroup(8, -1);
  await settle();
  clock.advance(499);
  await settle();
  assert.equal(desktop.events.length, 2);
  clock.advance(1);
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(desktop.events[2], { kind: "tab.removed", tab: "t2", origin: null, title: null, blocker: null });
  assert.ok(!fake.attached.has(8));

  fake.setGroup(7, 555);
  fake.setGroup(7, groupId);
  await settle();
  clock.advance(500);
  await settle();
  assert.equal(desktop.events.length, 3);
  assert.deepEqual(
    session()?.tabs.map((t) => t.ref),
    ["t1"],
  );
});

test("a session group moved to another window keeps the session, a removed group ends it", async () => {
  const clock = new ManualClock();
  const desktop = await sessionOnClock(clock);
  const groupId = fake.tabs.get(7)?.groupId ?? -1;
  fake.onGroupRemoved.fire({ id: groupId });
  fake.setGroup(7, -1);
  fake.setGroup(8, -1);
  fake.setGroup(7, groupId);
  fake.setGroup(8, groupId);
  await settle();
  clock.advance(500);
  await settle();
  assert.equal(desktop.events.length, 2);
  assert.equal(session()?.tabs.length, 2);

  fake.setGroup(7, -1);
  fake.setGroup(8, -1);
  fake.onGroupRemoved.fire({ id: groupId });
  await settle();
  clock.advance(500);
  await waitFor(() => desktop.closes.length === 1);
  assert.deepEqual(
    desktop.events.slice(2).map((e) => [e["kind"], e["tab"]]),
    [
      ["tab.removed", "t1"],
      ["tab.removed", "t2"],
    ],
  );
  assert.deepEqual(desktop.closes, [{ session: "s1", reason: "tabs_closed" }]);
  assert.equal(fake.attached.size, 0);
});

test("a popup from a session tab leaves the group at once, is offered and stays out of list_tabs and read_page", async () => {
  const desktop = await sessionWithTabs();
  const groupId = fake.tabs.get(7)?.groupId ?? -1;
  const popup = fake.openFrom(7, { id: 20, url: "https://sso.example.net/popup", title: "Sign in" });
  await waitFor(() => popup.groupId === -1);
  await waitFor(() => session()?.offered.length === 1);
  assert.deepEqual(session()?.offered, [{ tabId: 20, origin: null }]);
  fake.setGroup(20, groupId);
  await waitFor(() => popup.groupId === -1);
  assert.ok(!fake.attached.has(20));
  fake.snapshots.set(20, snapshotSample);
  assert.deepEqual(await result(desktop, desktop.call("s1", "list_tabs", null)), {
    result: {
      tabs: [
        { tab: "t1", title: "Example page", origin: "https://example.com" },
        { tab: "t2", title: "Docs", origin: "https://docs.example.org" },
      ],
    },
    error: null,
  });
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t3")), {
    result: null,
    error: "TAB_NOT_IN_SESSION",
  });
  assert.ok(!fake.cdpCalls.some((c) => c.tabId === 20));
  assert.equal(desktop.events.length, 2);

  fake.openFrom(99, { id: 21 });
  await settle();
  assert.equal(session()?.offered.length, 1);

  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 20, projectLabel: "speedwave" }), { ok: true, detail: "added" });
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(desktop.events[2], {
    kind: "tab.added",
    tab: "t3",
    origin: "https://sso.example.net",
    title: "Sign in",
    blocker: null,
  });
  assert.equal(popup.groupId, groupId);
  assert.deepEqual(session()?.offered, []);

  fake.openFrom(7, { id: 22 });
  await waitFor(() => session()?.offered.length === 1);
  fake.closeTab(22);
  await waitFor(() => session()?.offered.length === 0);
});

const OTHER_EXTENSION = "nngceckbapebfimnlniiiahkandclblb";

function events(desktop: FakeDesktop, from: number): [unknown, unknown][] {
  return desktop.events.slice(from).map((e) => [e["kind"], e["tab"]]);
}

test("a popup opened while the session queue is busy is offered and out of the group once the queue frees", async () => {
  const desktop = await sessionWithTabs();
  const groupId = fake.tabs.get(7)?.groupId ?? -1;
  const held = gate();
  const busy = serialized(() => held.wait);
  const popup = fake.openFrom(7, { id: 20 });
  await new Promise((resolve) => setTimeout(resolve, 20));
  fake.setGroup(20, groupId);
  held.release();
  await busy;
  await settle();
  assert.deepEqual(session()?.offered, [{ tabId: 20, origin: null }]);
  assert.equal(popup.groupId, -1);
  assert.equal(desktop.events.length, 2);
});

test("Cancel on Chrome's debugging bar stops the session: tabs stay, debugger off, one stop, calls get STOPPED_BY_USER", async () => {
  const desktop = await sessionWithTabs();
  const groupId = fake.tabs.get(7)?.groupId ?? -1;
  fake.detachFromOutside(7, "canceled_by_user");
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(desktop.events[2], { kind: "stop", tab: null, origin: null, title: null, blocker: null });
  assert.equal(fake.attached.size, 0);
  assert.equal(session()?.halted, true);
  assert.equal(session()?.stoppedBy, "chrome_bar");
  assert.deepEqual(
    session()?.tabs.map((t) => t.ref),
    ["t1", "t2"],
  );
  assert.equal(fake.tabs.get(7)?.groupId, groupId);
  assert.equal(fake.tabs.get(8)?.groupId, groupId);
  fake.onDetach.fire({ tabId: 8 }, "canceled_by_user");
  await settle();
  assert.equal(desktop.events.length, 3);
  fake.snapshots.set(7, snapshotSample);
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), {
    result: null,
    error: "STOPPED_BY_USER",
  });
  assert.deepEqual(await result(desktop, desktop.call("s1", "list_tabs", null)), {
    result: null,
    error: "STOPPED_BY_USER",
  });
  assert.deepEqual(await result(desktop, desktop.call("s1", "screenshot", "t1")), {
    result: null,
    error: "STOPPED_BY_USER",
  });
  assert.ok(!fake.cdpCalls.some((c) => c.method === "DOMSnapshot.captureSnapshot"));
  assert.ok(!fake.cdpCalls.some((c) => c.method === "Page.captureScreenshot"));
  fake.addTab({ id: 9, url: "https://example.org/", title: "Nine" });
  await assert.rejects(controller.handlePanelRequest({ cmd: "add_tab", tabId: 9, projectLabel: "speedwave" }), /stopped/);
  assert.ok(!fake.attached.has(9));
});

test("session.stop from Desktop stops the session as a Desktop stop, and a stop for another session changes nothing", async () => {
  const desktop = await sessionWithTabs();
  desktop.send("session.stop", {}, { session: "s9" });
  await settle();
  assert.equal(session()?.halted, false);
  desktop.send("session.stop", {}, { session: "s1" });
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(events(desktop, 2), [["stop", null]]);
  assert.equal(session()?.halted, true);
  assert.equal(session()?.stoppedBy, "desktop");
  assert.equal(fake.attached.size, 0);
  desktop.send("session.stop", {}, { session: "s1" });
  await settle();
  assert.equal(desktop.events.length, 3);
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "resume" }), { ok: true, detail: "resumed" });
  await waitFor(() => desktop.events.length === 4);
  assert.equal(session()?.stoppedBy, null);
});

test("Stop and Resume in the panel detach and re-attach every tab through the attach routine", async () => {
  const desktop = await sessionWithTabs();
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "stop" }), { ok: true, detail: "stopped" });
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(events(desktop, 2), [["stop", null]]);
  assert.equal(fake.attached.size, 0);
  assert.equal(session()?.stoppedBy, "person");
  await controller.handlePanelRequest({ cmd: "stop" });
  await settle();
  assert.equal(desktop.events.length, 3);

  fake.attachCalls.length = 0;
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "resume" }), { ok: true, detail: "resumed" });
  await waitFor(() => desktop.events.length === 4);
  assert.deepEqual(events(desktop, 3), [["resume", null]]);
  assert.deepEqual(fake.attachCalls, [7, 8]);
  assert.ok(fake.attached.has(7) && fake.attached.has(8));
  assert.equal(session()?.halted, false);
  assert.equal(session()?.stoppedBy, null);
  fake.snapshots.set(7, snapshotSample);
  assert.equal((await result(desktop, desktop.call("s1", "read_page", "t1")))["error"], null);
});

test("ext.hello reports a stopped session as halted", async () => {
  const desktop = await pairedAndReady();
  assert.equal(body(desktop, "ext.hello")["halted"], false);
  desktop.port.disconnect();
  await waitFor(() => status().state === "disconnected" && session() === null);
  fake.session.data.set("session", {
    id: "s1",
    projectLabel: "speedwave",
    level: "view",
    sites: { mode: "list", rules: [] },
    groupId: null,
    nextRef: 1,
    tabs: [],
    offered: [],
    halted: true,
    stoppedBy: "person",
    denied: [],
    consents: [],
    allowedAddresses: [],
    downloadBlocked: false,
    unsettledSites: [],
    sitesNotAdded: [],
  });
  await controller.connect();
  const next = latestDesktop({}, desktop.pairings);
  await waitFor(() => next.received.some((f) => f.type === "ext.hello"));
  assert.equal(body(next, "ext.hello")["halted"], true);
});

test("target_closed on a present tab pauses it with the blocking extension and re-attaches on its own", async () => {
  const clock = new ManualClock();
  const desktop = await sessionOnClock(clock);
  fake.targets.push(
    { id: "P", type: "page", url: "https://example.com/page", attached: false, tabId: 7 },
    { id: "O", type: "other", url: "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda/panel.html", attached: false },
    { id: "B", type: "other", url: `chrome-extension://${OTHER_EXTENSION}/overlay/menu.html`, attached: false },
  );
  fake.attachFailures.set(7, "Cannot access a chrome-extension:// URL of different extension");
  fake.detachFromOutside(7, "target_closed");
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(desktop.events[2], {
    kind: "tab.paused",
    tab: "t1",
    origin: null,
    title: null,
    blocker: OTHER_EXTENSION,
  });
  assert.equal(session()?.tabs[0]?.paused, true);
  assert.equal(fake.tabs.get(7)?.groupId, fake.tabs.get(8)?.groupId);
  fake.snapshots.set(7, snapshotSample);
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), {
    result: null,
    error: "BLOCKED_BY_OTHER_EXTENSION",
  });
  assert.equal((await result(desktop, desktop.call("s1", "list_tabs", null)))["error"], null);

  fake.attachCalls.length = 0;
  const attemptsAfter = async (ms: number): Promise<number> => {
    clock.advance(ms);
    await settle();
    return fake.attachCalls.length;
  };
  assert.equal(await attemptsAfter(999), 0);
  assert.equal(await attemptsAfter(1), 1);
  assert.equal(await attemptsAfter(1999), 1);
  assert.equal(await attemptsAfter(1), 2);
  assert.equal(await attemptsAfter(4000), 3);
  assert.equal(await attemptsAfter(8000), 4);
  assert.equal(await attemptsAfter(16000), 5);
  assert.equal(await attemptsAfter(29999), 5);
  assert.equal(await attemptsAfter(1), 6);
  assert.equal(await attemptsAfter(30000), 7);
  assert.equal(desktop.events.length, 3);

  fake.attachFailures.delete(7);
  assert.equal(await attemptsAfter(30000), 8);
  await waitFor(() => desktop.events.length === 4);
  assert.deepEqual(desktop.events[3], { kind: "tab.resumed", tab: "t1", origin: null, title: null, blocker: null });
  assert.equal(session()?.tabs[0]?.paused, false);
  assert.equal((await result(desktop, desktop.call("s1", "read_page", "t1")))["error"], null);
  assert.equal(await attemptsAfter(60000), 8);
});

test("a pause without another extension's frame among the targets has no blocker", async () => {
  const desktop = await sessionWithTabs();
  fake.targets.push({ id: "W", type: "worker", url: `chrome-extension://${OTHER_EXTENSION}/background.js`, attached: false });
  fake.attachFailures.set(7, "Another debugger is already attached");
  fake.detachFromOutside(7, "target_closed");
  await waitFor(() => desktop.events.length === 3);
  assert.equal(desktop.events[2]?.["blocker"], null);
});

test("a stop ends the re-attach of a paused tab and Resume attaches it again", async () => {
  const clock = new ManualClock();
  const desktop = await sessionOnClock(clock);
  fake.attachFailures.set(7, "Cannot access a chrome-extension:// URL of different extension");
  fake.detachFromOutside(7, "target_closed");
  await waitFor(() => desktop.events.length === 3);
  await controller.handlePanelRequest({ cmd: "stop" });
  await waitFor(() => desktop.events.length === 4);
  fake.attachCalls.length = 0;
  clock.advance(120_000);
  await settle();
  assert.deepEqual(fake.attachCalls, []);

  await controller.handlePanelRequest({ cmd: "resume" });
  await waitFor(() => desktop.events.length === 6);
  assert.deepEqual(events(desktop, 3), [
    ["stop", null],
    ["resume", null],
    ["tab.paused", "t1"],
  ]);
  assert.ok(fake.attached.has(8));
  fake.attachFailures.delete(7);
  clock.advance(1000);
  await waitFor(() => desktop.events.length === 7);
  assert.deepEqual(events(desktop, 6), [["tab.resumed", "t1"]]);
  assert.ok(fake.attached.has(7));
});

test("a paused tab that navigated to another origin leaves the session as offered when it re-attaches", async () => {
  const clock = new ManualClock();
  const desktop = await sessionOnClock(clock);
  fake.detachFromOutside(7, "target_closed");
  await waitFor(() => desktop.events.length === 3);
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.url = "https://other.example.net/";
  fake.onUpdated.fire(7, { status: "complete" });
  await settle();
  clock.advance(1000);
  await waitFor(() => desktop.events.length === 4);
  assert.deepEqual(events(desktop, 3), [["tab.removed", "t1"]]);
  assert.deepEqual(session()?.offered, [{ tabId: 7, origin: "https://other.example.net" }]);
  assert.ok(!fake.attached.has(7));
});

test("a paused tab a page script moved to an allowed origin declined in this session resumes held", async () => {
  const clock = new ManualClock();
  controller = testController({ clock });
  const desktop = await browseSession();
  decline("https://docs.example.org");
  fake.detachFromOutside(7, "target_closed");
  await waitFor(() => desktop.events.length === 2);
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.url = "https://docs.example.org/start";
  fake.snapshots.set(7, snapshotOf("https://docs.example.org/start"));
  fake.onUpdated.fire(7, { status: "complete" });
  await settle();
  clock.advance(1000);
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(events(desktop, 2), [["tab.resumed", "t1"]]);
  assert.equal(session()?.tabs[0]?.heldOrigin, "https://docs.example.org");
  assert.deepEqual(session()?.consents, []);
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), { result: null, error: "CONSENT_DENIED" });
  assert.deepEqual(session()?.consents, []);
  assert.ok(!fake.cdpCalls.some((c) => c.method === "DOMSnapshot.captureSnapshot"));
});

test("a re-attach whose origin cannot be read does not resume the tab and tries again", async () => {
  const clock = new ManualClock();
  const desktop = await sessionOnClock(clock);
  fake.detachFromOutside(7, "target_closed");
  await waitFor(() => desktop.events.length === 3);
  fake.failingMethods.add("Target.getTargetInfo");
  clock.advance(1000);
  await settle();
  assert.equal(desktop.events.length, 3);
  assert.equal(session()?.tabs[0]?.paused, true);
  assert.ok(!fake.attached.has(7));
  fake.failingMethods.delete("Target.getTargetInfo");
  clock.advance(2000);
  await waitFor(() => desktop.events.length === 4);
  assert.deepEqual(events(desktop, 3), [["tab.resumed", "t1"]]);
  assert.ok(fake.attached.has(7));
});

for (const [what, interrupt, code] of [
  ["Stop", async () => void (await controller.handlePanelRequest({ cmd: "stop" })), "STOPPED_BY_USER"],
  ["a pause", async () => fake.detachFromOutside(7, "target_closed"), "BLOCKED_BY_OTHER_EXTENSION"],
] as const) {
  test(`a snapshot that completes after ${what} is not returned`, async () => {
    const clock = new ManualClock();
    const desktop = await sessionOnClock(clock);
    fake.snapshots.set(7, snapshotSample);
    fake.attachFailures.set(7, "Cannot access a chrome-extension:// URL of different extension");
    const held = gate();
    fake.cdp.set("DOMSnapshot.captureSnapshot", async () => {
      await held.wait;
      return structuredClone(snapshotSample);
    });
    const id = desktop.call("s1", "read_page", "t1");
    await waitFor(() => fake.cdpCalls.some((c) => c.method === "DOMSnapshot.captureSnapshot"));
    await interrupt();
    await waitFor(() => desktop.events.length === 3);
    held.release();
    assert.deepEqual(await result(desktop, id), { result: null, error: code });
    assert.doesNotMatch(JSON.stringify(desktop.received), /Visible/);
  });
}

for (const [what, interrupt, code] of [
  ["Stop", async () => void (await controller.handlePanelRequest({ cmd: "stop" })), "STOPPED_BY_USER"],
  ["a pause", async () => fake.detachFromOutside(7, "target_closed"), "BLOCKED_BY_OTHER_EXTENSION"],
] as const) {
  test(`a screenshot that completes after ${what} returns no image`, async () => {
    const desktop = await screenshotSetup();
    fake.attachFailures.set(7, "Cannot access a chrome-extension:// URL of different extension");
    const held = gate();
    fake.cdp.set("Page.captureScreenshot", async () => {
      await held.wait;
      return { data: SHOT_PNG };
    });
    const id = desktop.call("s1", "screenshot", "t1");
    await waitFor(() => fake.cdpCalls.some((c) => c.method === "Page.captureScreenshot"));
    await interrupt();
    await waitFor(() => desktop.events.length === 3);
    held.release();
    assert.deepEqual(await result(desktop, id), { result: null, error: code });
    assert.doesNotMatch(JSON.stringify(desktop.received), /_9j_/);
  });

  test(`a screenshot that fails after ${what} answers with the code of the new state`, async () => {
    const desktop = await screenshotSetup();
    fake.attachFailures.set(7, "Cannot access a chrome-extension:// URL of different extension");
    const held = gate();
    fake.cdp.set("Page.captureScreenshot", async () => {
      await held.wait;
      throw new Error("Target closed");
    });
    const id = desktop.call("s1", "screenshot", "t1");
    await waitFor(() => fake.cdpCalls.some((c) => c.method === "Page.captureScreenshot"));
    await interrupt();
    await waitFor(() => desktop.events.length === 3);
    held.release();
    assert.deepEqual(await result(desktop, id), { result: null, error: code });
  });
}

test("Resume sends resume and lets calls in only after every tab is re-attached", async () => {
  const desktop = await sessionWithTabs();
  await controller.handlePanelRequest({ cmd: "stop" });
  await waitFor(() => desktop.events.length === 3);
  const held = gate();
  fake.attachGates.set(8, held.wait);
  const resuming = controller.handlePanelRequest({ cmd: "resume" });
  await waitFor(() => fake.attachCalls.includes(8));
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.equal(desktop.events.length, 3);
  assert.equal(session()?.halted, true);
  held.release();
  await resuming;
  await waitFor(() => desktop.events.length === 4);
  assert.deepEqual(events(desktop, 3), [["resume", null]]);
  assert.equal(session()?.halted, false);
});

test("a Resume whose re-attach fails for another reason than another extension drops the tab as detached", async () => {
  const desktop = await sessionWithTabs();
  await controller.handlePanelRequest({ cmd: "stop" });
  await waitFor(() => desktop.events.length === 3);
  fake.attachFailures.set(7, "Cannot attach to this target.");
  await controller.handlePanelRequest({ cmd: "resume" });
  await waitFor(() => desktop.events.length === 5);
  assert.deepEqual(events(desktop, 3), [
    ["resume", null],
    ["debugger.detached", "t1"],
  ]);
  assert.deepEqual(desktop.events[4], {
    kind: "debugger.detached",
    tab: "t1",
    origin: "https://example.com",
    title: null,
    blocker: null,
  });
  assert.deepEqual(
    session()?.tabs.map((t) => t.ref),
    ["t2"],
  );
  assert.equal(fake.tabs.get(7)?.groupId, -1);
});

test("an op in flight when the debugger detaches answers with the code of the new state", async () => {
  controller = testController({ cdpTimeoutMs: 2_000 });
  const desktop = await sessionWithTabs();
  fake.hung.add(7);
  const paused = desktop.call("s1", "read_page", "t1");
  await waitFor(() => fake.cdpCalls.some((c) => c.tabId === 7 && c.method === "Target.setAutoAttach"));
  fake.attachFailures.set(7, "Cannot access a chrome-extension:// URL of different extension");
  fake.detachFromOutside(7, "target_closed");
  assert.deepEqual(await result(desktop, paused), { result: null, error: "BLOCKED_BY_OTHER_EXTENSION" });

  fake.hung.add(8);
  const stopped = desktop.call("s1", "read_page", "t2");
  await waitFor(() => fake.cdpCalls.some((c) => c.tabId === 8 && c.method === "Target.setAutoAttach"));
  fake.detachFromOutside(8, "canceled_by_user");
  assert.deepEqual(await result(desktop, stopped), { result: null, error: "STOPPED_BY_USER" });
  assert.equal(
    fake.cdpCalls.filter((c) => c.method === "Target.setAutoAttach").length,
    2,
    "no retry after the detach",
  );
});

test("the action badge shows a stopped session, a paused tab and a running operation", async () => {
  controller = testController({ cdpTimeoutMs: 2_000 });
  fake.badge = "!";
  const desktop = await sessionWithTabs();
  assert.equal(fake.badge, "");
  fake.hung.add(7);
  const id = desktop.call("s1", "read_page", "t1");
  await waitFor(() => fake.badge === "...");
  fake.attachFailures.set(7, "Cannot access a chrome-extension:// URL of different extension");
  fake.detachFromOutside(7, "target_closed");
  await result(desktop, id);
  await waitFor(() => fake.badge === "II");
  await controller.handlePanelRequest({ cmd: "stop" });
  await waitFor(() => fake.badge === "!");
  fake.attachFailures.delete(7);
  fake.hung.delete(7);
  await controller.handlePanelRequest({ cmd: "resume" });
  await waitFor(() => fake.badge === "");
  await controller.handlePanelRequest({ cmd: "end" });
  assert.equal(fake.badge, "");
});

test("session.close for the old session followed by session.open replaces the session", async () => {
  const desktop = await sessionWithTabs();
  desktop.send("session.close", { reason: "closed" }, { session: "s1" });
  desktop.openSession("s2", "speedwave");
  await waitFor(() => session()?.id === "s2");
  assert.deepEqual(session()?.tabs, []);
  assert.equal(fake.attached.size, 0);
  assert.equal(fake.tabs.get(7)?.groupId, -1);
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" }), { ok: true, detail: "added" });
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(desktop.events[2], { kind: "tab.added", tab: "t1", origin: "https://example.com", title: "Example page", blocker: null });
  assert.equal(desktop.received.filter((f) => f.type === "event").at(-1)?.session, "s2");
  assert.deepEqual(await result(desktop, desktop.call("s1", "list_tabs", null)), { result: null, error: "NO_SESSION" });
  assert.equal(status().state, "ready");
});

test("a pending tab is added when session.open follows session.close for a stale session", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true, url: "https://example.com/page", title: "Example page" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.send("session.close", { reason: "closed" }, { session: "s0" });
  desktop.openSession("s1", "speedwave");
  await waitFor(() => desktop.events.length === 1);
  assert.equal(session()?.id, "s1");
  assert.deepEqual(desktop.events[0], { kind: "tab.added", tab: "t1", origin: "https://example.com", title: "Example page", blocker: null });
  assert.equal(status().state, "ready");
});

test("losing the connection ends the session and reports it in the next ext.hello", async () => {
  const desktop = await sessionWithTabs();
  desktop.port.disconnect();
  await waitFor(() => session() === null && status().state === "disconnected");
  assert.equal(fake.attached.size, 0);
  assert.equal(fake.tabs.get(7)?.groupId, -1);
  await controller.connect();
  const next = latestDesktop({}, desktop.pairings);
  await waitFor(() => next.authenticated);
  assert.deepEqual(body(next, "ext.hello")["lost_sessions"], ["s1"]);
  await waitFor(() => status().state === "ready" && (fake.session.data.get("lost_sessions") as string[]).length === 0);
});

test("lost sessions stay stored until auth.ok, so a connection that ends before it reports them again", async () => {
  const desktop = await sessionWithTabs();
  desktop.port.disconnect();
  await waitFor(() => session() === null && status().state === "disconnected");
  assert.deepEqual(fake.session.data.get("lost_sessions"), ["s1"]);
  const stalledLink = await controller.connect();
  const stalled = latestDesktop({ ignore: ["auth.hello"] }, desktop.pairings);
  await waitFor(() => stalled.received.some((f) => f.type === "auth.hello"));
  assert.deepEqual(body(stalled, "ext.hello")["lost_sessions"], ["s1"]);
  assert.deepEqual(fake.session.data.get("lost_sessions"), ["s1"]);
  stalled.port.disconnect();
  await waitFor(() => stalledLink.isClosed);
  await controller.connect();
  const next = latestDesktop({}, desktop.pairings);
  await waitFor(() => next.authenticated && status().state === "ready");
  assert.deepEqual(body(next, "ext.hello")["lost_sessions"], ["s1"]);
  await waitFor(() => (fake.session.data.get("lost_sessions") as string[]).length === 0);
});

test("NO_PROJECT from Desktop clears the pending tab, shows the code and the next project.active refreshes the label", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.announce("other");
  desktop.send("error", { code: "NO_PROJECT" });
  await waitFor(() => status().error === "NO_PROJECT" && fake.session.data.get("active_project") === "other");
  assert.equal(fake.session.data.get("pending_tabs"), undefined);
  assert.equal(status().state, "ready");
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "other" }), {
    ok: true,
    detail: "session_requested",
  });
  await waitFor(() => desktop.sessionRequests === 2);
  assert.deepEqual(desktop.requestedProjects, ["speedwave", "other"]);
});

test("pairing with the fixture keys and nonces shows the fixture code and stores the fixture K", async () => {
  const vector = JSON.parse(
    readFileSync(new URL("../../crates/browser-protocol/fixtures/crypto-v1.json", import.meta.url), "utf8"),
  ) as Record<string, string> & { ext_key: { jwk: JsonWebKey; public: string }; desktop_key: { scalar: string } };
  const b = (name: string) => Buffer.from(vector[name] ?? "", "base64url");
  fake.local.data.set("ext_install_id", vector["ext_install_id"]);
  const nonces = [b("ext_nonce"), b("auth_ext_nonce")];
  controller = createController({
    channel: "dev",
    browser: { brand: "Google Chrome", major: 140 },
    keyStore,
    randomBytes: () => new Uint8Array(nonces.shift() ?? Buffer.alloc(32)),
    generateKeyPair: async () => ({
      privateKey: await crypto.subtle.importKey("jwk", vector.ext_key.jwk, { name: "ECDH", namedCurve: "P-256" }, false, [
        "deriveBits",
      ]),
      publicKey: await crypto.subtle.importKey(
        "raw",
        Buffer.from(vector.ext_key.public, "base64url"),
        { name: "ECDH", namedCurve: "P-256" },
        true,
        [],
      ),
    }),
  });
  await unpairedAndClosed();
  await controller.handlePanelRequest({ cmd: "pair" });
  const desktop = latestDesktop({
    pairingWindowOpen: true,
    desktopPrivate: Buffer.from(vector.desktop_key.scalar, "base64url"),
    desktopNonce: b("desktop_nonce"),
    pairNonce: b("pair_nonce"),
    pairingId: vector["pairing_id"],
    instance: "0123456789abcdef",
  });
  await waitFor(() => status().state === "code");
  assert.equal(status().code, vector["code"]);
  assert.equal(body(desktop, "pair.request")["commitment"], vector["commitment"]);
  assert.ok(desktop.confirm(vector["code"] ?? ""));
  await waitFor(() => desktop.authenticated && status().state === "ready");
  assert.ok(keyStore.key !== null && (await sameHmacKey(keyStore.key, b("k"))));
  assert.equal(body(desktop, "auth.hello")["ext_nonce"], vector["auth_ext_nonce"]);
  assert.equal(fake.local.data.get("pairing_id"), vector["pairing_id"]);
  const wire = JSON.stringify(desktop.received);
  for (const secret of ["k", "z", "k_d2e", "k_e2d"]) {
    assert.ok(!wire.includes(vector[secret] ?? "?"), `${secret} appears in a frame`);
  }
  assert.ok(!wire.includes(vector.ext_key.jwk.d ?? "?"));
});

test("a page without a web origin cannot be added", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true, url: "https://example.com/", title: "Example" });
  fake.addTab({ id: 8, url: "about:blank", title: "" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => desktop.events.length === 1);
  await assert.rejects(controller.handlePanelRequest({ cmd: "add_tab", tabId: 8, projectLabel: "speedwave" }), /Only web pages/);
  assert.equal(fake.tabs.get(8)?.groupId, -1);
  assert.ok(!fake.attached.has(8));
  assert.equal(session()?.tabs.length, 1);
});

test("a page on the fixed denylist cannot be added, directly or while the session opens, and reaches Desktop as no session tab", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true, url: "https://example.com/", title: "Example" });
  fake.addTab({ id: 8, url: "https://accounts.google.com/signin", title: "Sign in" });
  fake.addTab({ id: 9, url: "https://my.1password.com/vaults", title: "Vault" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 9, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => desktop.events.length === 1 && status().error === "ORIGIN_DENIED_FIXED");
  await assert.rejects(controller.handlePanelRequest({ cmd: "add_tab", tabId: 8, projectLabel: "speedwave" }), /cannot be added to a session/);
  await serialized(async () => undefined);
  for (const tabId of [8, 9]) {
    assert.equal(fake.tabs.get(tabId)?.groupId, -1);
    assert.ok(!fake.attached.has(tabId));
  }
  assert.deepEqual(session()?.tabs.map((t) => t.origin), ["https://example.com"]);
  assert.deepEqual(desktop.events.map((e) => [e["kind"], e["origin"]]), [["tab.added", "https://example.com"]]);
});

test("a first tab on the fixed denylist shows ORIGIN_DENIED_FIXED and Desktop gets the empty session closed", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 9, active: true, url: "https://my.1password.com/vaults", title: "Vault" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 9, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => status().error === "ORIGIN_DENIED_FIXED");
  assert.equal(status().state, "ready");
  assert.equal(fake.tabs.get(9)?.groupId, -1);
  assert.ok(!fake.attached.has(9));
  assert.equal(session(), null);
  assert.deepEqual(desktop.closes, [{ session: "s1", reason: "tabs_closed" }]);
  assert.deepEqual(desktop.events, []);
});

test("a later first tab that opens its session clears the refusal of the first tab before it", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 9, active: true, url: "https://my.1password.com/vaults", title: "Vault" });
  fake.addTab({ id: 7, url: "https://example.com/", title: "Example" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 9, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => status().error === "ORIGIN_DENIED_FIXED" && session() === null);
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 2);
  desktop.openSession("s2", "speedwave");
  await waitFor(() => desktop.events.length === 1);
  await serialized(async () => undefined);
  assert.equal(status().error, null);
  assert.deepEqual(session()?.tabs.map((t) => t.origin), ["https://example.com"]);
});

test("a failed attach on session.open keeps the connection, shows TAB_UNAVAILABLE and closes the empty session", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true });
  fake.attached.add(7);
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => status().error === "TAB_UNAVAILABLE");
  assert.equal(status().state, "ready");
  assert.equal(fake.tabs.get(7)?.groupId, -1);
  assert.equal(session(), null);
  assert.deepEqual(desktop.closes, [{ session: "s1", reason: "tabs_closed" }]);
  assert.deepEqual(desktop.events, []);
});

const LINK_TARGET = "https://example.com/doc?key=HREF-SECRET-2";

async function linkedSession(policy: SessionPolicy = BROWSE): Promise<FakeDesktop> {
  const desktop = await browseSession(policy);
  fake.snapshots.set(7, fixture("snapshot-page"));
  await result(desktop, desktop.call("s1", "read_page", "t1"));
  assert.deepEqual(session()?.tabs[0]?.links, [101, 103]);
  fake.cdpCalls.length = 0;
  return desktop;
}

function follow(desktop: FakeDesktop, link: string, op = "navigate", tab = "t1"): Promise<Record<string, unknown>> {
  return result(desktop, desktop.call("s1", op, tab, null, { link }));
}

function open(desktop: FakeDesktop, url: string): Promise<Record<string, unknown>> {
  return result(desktop, desktop.call("s1", "navigate", "t1", null, { url }));
}

function pausedSteps(): [string, string, string][] {
  return fake.paused.map((p) => [p.stage, p.url, p.decision === "fail" ? `fail ${p.errorReason ?? ""}` : p.decision]);
}

test("navigate follows a link of the last read with Fetch on only around Page.navigate and answers the tab and origin", async () => {
  const desktop = await linkedSession();
  assert.deepEqual(await follow(desktop, "e103"), { result: { tab: "t1", origin: "https://example.com" }, error: null });
  const methods = fake.cdpCalls.map((c) => c.method);
  assert.deepEqual(methods.slice(0, 5), [
    "DOMSnapshot.captureSnapshot",
    "Page.enable",
    "Page.getFrameTree",
    "Fetch.enable",
    "Page.navigate",
  ]);
  assert.ok(methods.indexOf("Fetch.disable") > methods.indexOf("Page.navigate"));
  assert.deepEqual(fake.cdpCalls.find((c) => c.method === "Fetch.enable")?.params, {
    patterns: [
      { resourceType: "Document", requestStage: "Request" },
      { resourceType: "Document", requestStage: "Response" },
    ],
  });
  assert.deepEqual(pausedSteps(), [
    ["request", LINK_TARGET, "continue"],
    ["response", LINK_TARGET, "continue"],
  ]);
  assert.equal(fake.tabs.get(7)?.url, LINK_TARGET);
  assert.ok(!fake.fetchEnabled.has(7));
  assert.deepEqual(session()?.tabs[0]?.links, []);
  assert.deepEqual(fake.session.data.get("agent_navigations"), {});
  assert.doesNotMatch(JSON.stringify(desktop.received), /HREF-SECRET/);
});

function homePage(...text: string[]): unknown {
  return domSnapshot({ url: "https://example.com/", body: text.map((line) => ["P", {}, line]) });
}

test("navigate answers once the text a script adds after the load has stopped changing, so the next read has it", async () => {
  const desktop = await linkedSession();
  fake.snapshots.set(7, homePage("A project from the"));
  const late = setTimeout(() => fake.snapshots.set(7, homePage("A project from the", "Speedwave team: 12 open issues")), 300);
  try {
    assert.deepEqual(await open(desktop, "https://example.com/"), { result: { tab: "t1", origin: "https://example.com" }, error: null });
  } finally {
    clearTimeout(late);
  }
  const read = await result(desktop, desktop.call("s1", "read_page", "t1"));
  assert.match(String((read["result"] as Record<string, unknown>)["text"]), /Speedwave team: 12 open issues/);
});

test("navigate on a page whose text never settles answers after the cap without an error", async () => {
  const desktop = await linkedSession();
  let tick = 0;
  const ticking = setInterval(() => fake.snapshots.set(7, homePage(`Clock ${++tick}`)), 100);
  const started = Date.now();
  try {
    assert.deepEqual(await open(desktop, "https://example.com/"), { result: { tab: "t1", origin: "https://example.com" }, error: null });
  } finally {
    clearInterval(ticking);
  }
  const took = Date.now() - started;
  assert.ok(took >= 2_500 && took < 4_000, `${took} ms`);
});

test("a redirect to an origin outside the sites policy fails at the Request stage, and a later human navigation is not paused", async () => {
  const desktop = await linkedSession();
  fake.redirects.set(LINK_TARGET, "https://evil.example/landing?leak=1");
  assert.deepEqual(await follow(desktop, "e103"), { result: null, error: "ORIGIN_NOT_ALLOWED" });
  assert.deepEqual(pausedSteps(), [
    ["request", LINK_TARGET, "continue"],
    ["response", LINK_TARGET, "continue"],
    ["request", "https://evil.example/landing?leak=1", "fail BlockedByClient"],
  ]);
  assert.equal(fake.tabs.get(7)?.url, "https://example.com/page");
  assert.ok(!fake.fetchEnabled.has(7));
  assert.ok(fake.attached.has(7));

  fake.paused.length = 0;
  await fake.load(7, "https://evil.example/");
  assert.deepEqual(fake.paused, []);
  await waitFor(() => session() === null);
  assert.equal(desktop.events.at(-1)?.["kind"], "tab.removed");
  assert.doesNotMatch(JSON.stringify(desktop.received), /leak=1/);
});

function pauseFrame(requestId: string, url: string, frameId: string, attachment = false): void {
  const params: Record<string, unknown> = { requestId, request: { url }, frameId, resourceType: "Document" };
  if (attachment) {
    params["responseStatusCode"] = 200;
    params["responseHeaders"] = [{ name: "Content-Disposition", value: "attachment; filename=f.zip" }];
  }
  fake.onEvent.fire({ tabId: 7 }, "Fetch.requestPaused", params);
}

function released(ids: string[]): [string, unknown][] {
  return fake.cdpCalls
    .filter((c) => ids.includes(String(c.params["requestId"])))
    .map((c): [string, unknown] => [c.method, c.params["requestId"]])
    .sort((a, b) => String(a[1]).localeCompare(String(b[1])));
}

for (const policy of [BROWSE, { level: "browse", sites: { mode: "ask", rules: ["https://example.com"] } }] as const) {
  test(`iframe documents paused during an agent navigation continue without a decision, a consent or a refusal (${policy.sites.mode} mode)`, async () => {
    const desktop = await linkedSession(policy);
    const frames = ["F1", "F2", "F3", "F4"];
    fake.cdp.set("Page.navigate", async (call) => {
      pauseFrame("F1", "https://docs.example.org/frame", "child");
      pauseFrame("F2", "https://evil.example/frame", "child");
      pauseFrame("F3", "https://new.example/frame", "child");
      pauseFrame("F4", "https://example.com/file.zip", "child", true);
      await waitFor(() => released(frames).length === frames.length);
      return fake.load(call.tabId, String(call.params["url"]));
    });
    assert.deepEqual(await follow(desktop, "e103"), { result: { tab: "t1", origin: "https://example.com" }, error: null });
    assert.deepEqual(released(frames), frames.map((id) => ["Fetch.continueRequest", id]));
    assert.deepEqual(session()?.consents, []);
    assert.equal(fake.badge, "");

    fake.cdp.delete("Page.navigate");
    fake.redirects.set(LINK_TARGET, "https://evil.example/landing");
    const refusal = policy.sites.mode === "list" ? "ORIGIN_NOT_ALLOWED" : "CONSENT_PENDING";
    assert.deepEqual(await open(desktop, LINK_TARGET), { result: null, error: refusal });
    assert.deepEqual(pausedSteps().at(-1), ["request", "https://evil.example/landing", "fail BlockedByClient"]);
  });
}

test("a link that is not among the links of the last read, or no longer an A element, is STALE_REF without a navigation", async () => {
  const desktop = await linkedSession();
  assert.deepEqual(await follow(desktop, "e999"), { result: null, error: "STALE_REF" });
  assert.deepEqual(await follow(desktop, "e1019"), { result: null, error: "STALE_REF" });
  assert.deepEqual(await follow(desktop, "e201"), { result: null, error: "STALE_REF" });
  const changed = fixture("snapshot-page") as { strings: string[] };
  changed.strings[11] = "SPAN";
  fake.snapshots.set(7, changed);
  assert.deepEqual(await follow(desktop, "e103"), { result: null, error: "STALE_REF" });
  fake.snapshots.set(7, fixture("snapshot-page"));
  fake.onUpdated.fire(7, { status: "loading" });
  await waitFor(() => session()?.tabs[0]?.links.length === 0);
  assert.deepEqual(await follow(desktop, "e103"), { result: null, error: "STALE_REF" });
  assert.ok(!fake.cdpCalls.some((c) => c.method === "Page.navigate"));
});

const ASK = { level: "browse", sites: { mode: "ask", rules: ["https://example.com"] } } as const;

test("an allowed origin opens without a prompt, also as a redirect target", async () => {
  const desktop = await linkedSession();
  fake.redirects.set("https://docs.example.org/away", "https://wiki.example.org/");
  assert.deepEqual(await open(desktop, "https://docs.example.org/away"), {
    result: { tab: "t1", origin: "https://wiki.example.org" },
    error: null,
  });
  assert.deepEqual(session()?.consents, []);
  assert.equal(fake.badge, "");
});

test("a consent a failed navigate queued for its redirect target stays queued after the op and the next one", async () => {
  const desktop = await linkedSession(ASK);
  fake.redirects.set(LINK_TARGET, "https://new.example/landing");
  assert.deepEqual(await follow(desktop, "e103"), { result: null, error: "CONSENT_PENDING" });
  assert.equal(fake.tabs.get(7)?.url, "https://example.com/page");
  assert.equal((await result(desktop, desktop.call("s1", "read_page", "t1")))["error"], null);
  assert.deepEqual(session()?.consents, [{ origin: "https://new.example", address: null }]);
  assert.equal(fake.badge, "?");
});

test("a consent queued during a navigate abandoned on a failing Page.navigate stays queued", async () => {
  const desktop = await linkedSession(ASK);
  fake.cdp.set("Page.navigate", async () => {
    pauseFrame("R1", "https://new.example/landing", "main");
    await waitFor(() => session()?.consents.length === 1);
    throw new Error("Page.navigate failed");
  });
  assert.deepEqual(await follow(desktop, "e103"), { result: null, error: "TAB_UNAVAILABLE" });
  assert.deepEqual(session()?.consents, [{ origin: "https://new.example", address: null }]);
  assert.equal(fake.badge, "?");
});

test("ask mode: a new site waits for approval with the address the agent built, an approval sends site.approved and the retry goes through, a decline is CONSENT_DENIED", async () => {
  const desktop = await linkedSession({ level: "browse", sites: { mode: "ask", rules: [] } });
  assert.deepEqual(await open(desktop, "https://new.example/start?q=1"), { result: null, error: "CONSENT_PENDING" });
  assert.deepEqual(session()?.consents, [{ origin: "https://new.example", address: "https://new.example/start?q=1" }]);
  assert.equal(fake.badge, "?");
  await controller.handlePanelRequest({ cmd: "consent", origin: "https://new.example", address: "https://new.example/start?q=1", allow: true });
  await waitFor(() => desktop.events.some((e) => e["kind"] === "site.approved"));
  assert.deepEqual(
    desktop.events.find((e) => e["kind"] === "site.approved"),
    { kind: "site.approved", tab: null, origin: "https://new.example", title: null, blocker: null },
  );
  assert.doesNotMatch(JSON.stringify(desktop.received), /q=1/);
  assert.equal(fake.badge, "");
  assert.deepEqual(await open(desktop, "https://new.example/start?q=1"), { result: { tab: "t1", origin: "https://new.example" }, error: null });

  assert.deepEqual(await open(desktop, "https://other.example/"), { result: null, error: "CONSENT_PENDING" });
  await controller.handlePanelRequest({ cmd: "consent", origin: "https://other.example", address: null, allow: false });
  assert.deepEqual(await open(desktop, "https://other.example/"), { result: null, error: "CONSENT_DENIED" });
  assert.deepEqual(session()?.consents, []);
  assert.equal(fake.tabs.get(7)?.url, "https://new.example/start?q=1");
});

function openNewSite(desktop: FakeDesktop, url: string): Promise<Record<string, unknown>> {
  return result(desktop, desktop.call("s1", "navigate", "t1", null, { url, newSite: true }));
}

test("ask mode: an address Desktop marks as a new site needs an Allow of that exact address, also after its site was allowed", async () => {
  const desktop = await linkedSession({ level: "browse", sites: { mode: "ask", rules: [] } });
  const shown = "https://new.example/start?q=1";
  const other = "https://new.example/export?data=secret";
  assert.deepEqual(await openNewSite(desktop, shown), { result: null, error: "CONSENT_PENDING" });
  await controller.handlePanelRequest({ cmd: "consent", origin: "https://new.example", address: shown, allow: true });
  assert.deepEqual(session()?.sites.rules, ["https://new.example"]);
  assert.deepEqual(await openNewSite(desktop, other), { result: null, error: "CONSENT_PENDING" });
  assert.deepEqual(session()?.consents, [{ origin: "https://new.example", address: other }]);
  assert.equal(fake.tabs.get(7)?.url, "https://example.com/page");
  assert.deepEqual(await openNewSite(desktop, shown), { result: { tab: "t1", origin: "https://new.example" }, error: null });
  assert.deepEqual(await openNewSite(desktop, shown), { result: null, error: "CONSENT_PENDING" });
});

test("ask mode: approving a prompt without an address does not let a marked address to that site through", async () => {
  const desktop = await linkedSession({ level: "browse", sites: { mode: "ask", rules: [] } });
  assert.equal(await checkTarget("https://new.example/landing", null), "CONSENT_PENDING");
  await controller.handlePanelRequest({ cmd: "consent", origin: "https://new.example", address: null, allow: true });
  const built = "https://new.example/export?data=secret";
  assert.deepEqual(await openNewSite(desktop, built), { result: null, error: "CONSENT_PENDING" });
  assert.deepEqual(session()?.consents, [{ origin: "https://new.example", address: built }]);
  assert.equal(fake.tabs.get(7)?.url, "https://example.com/page");
});

test("ask mode: a link of a tab the person added on a site outside the list raises the approval without leaving the page", async () => {
  const desktop = await linkedSession({ level: "browse", sites: { mode: "ask", rules: [] } });
  assert.deepEqual(await follow(desktop, "e103"), { result: null, error: "CONSENT_PENDING" });
  assert.deepEqual(session()?.consents, [{ origin: "https://example.com", address: null }]);
  assert.equal(fake.tabs.get(7)?.url, "https://example.com/page");
  assert.deepEqual(session()?.tabs.map((t) => t.ref), ["t1"]);
  assert.ok(!fake.cdpCalls.some((c) => c.method === "Page.navigate"));
  await controller.handlePanelRequest({ cmd: "consent", origin: "https://example.com", address: null, allow: true });
  assert.deepEqual(await follow(desktop, "e103"), { result: { tab: "t1", origin: "https://example.com" }, error: null });
});

test("a navigation target on the fixed denylist or outside the web is ORIGIN_DENIED_FIXED before any request", async () => {
  const desktop = await linkedSession({ level: "browse", sites: { mode: "ask", rules: ["*.google.com"] } });
  assert.deepEqual(await open(desktop, "https://accounts.google.com/"), { result: null, error: "ORIGIN_DENIED_FIXED" });
  assert.deepEqual(await open(desktop, "https://admin.google.com/ac/users"), { result: null, error: "ORIGIN_DENIED_FIXED" });
  const changed = fixture("snapshot-page") as { strings: string[] };
  changed.strings[19] = "javascript:alert(1)";
  fake.snapshots.set(7, changed);
  assert.deepEqual(await follow(desktop, "e103"), { result: null, error: "ORIGIN_DENIED_FIXED" });
  assert.ok(!fake.cdpCalls.some((c) => c.method === "Page.navigate"));
  assert.deepEqual(session()?.consents, []);
});

test("a response with content-disposition attachment fails the navigation with NAV_BLOCKED", async () => {
  const desktop = await linkedSession();
  fake.attachments.add(LINK_TARGET);
  assert.deepEqual(await follow(desktop, "e103"), { result: null, error: "NAV_BLOCKED" });
  assert.deepEqual(pausedSteps(), [
    ["request", LINK_TARGET, "continue"],
    ["response", LINK_TARGET, "fail BlockedByClient"],
  ]);
  assert.ok(!fake.fetchEnabled.has(7));
});

test("a paused request outside an agent navigation continues and turns Fetch off; a live mark from a restarted worker still decides", async () => {
  await linkedSession();
  fake.onEvent.fire({ tabId: 7 }, "Fetch.requestPaused", { requestId: "H1", request: { url: "https://evil.example/" } });
  await waitFor(() => fake.cdpCalls.some((c) => c.method === "Fetch.disable"));
  assert.deepEqual(
    fake.cdpCalls.map((c) => [c.method, c.params["requestId"] ?? null]),
    [
      ["Fetch.continueRequest", "H1"],
      ["Fetch.disable", null],
    ],
  );
  fake.cdpCalls.length = 0;
  fake.session.data.set("agent_navigations", { "7": Date.now() + 10_000 });
  pauseFrame("A1", "https://evil.example/", "main");
  pauseFrame("A2", "https://example.com/next", "main");
  pauseFrame("A3", "https://evil.example/frame", "child");
  await waitFor(() => released(["A1", "A2", "A3"]).length === 3);
  assert.deepEqual(released(["A1", "A2", "A3"]), [
    ["Fetch.failRequest", "A1"],
    ["Fetch.continueRequest", "A2"],
    ["Fetch.continueRequest", "A3"],
  ]);
  assert.deepEqual(session()?.consents, []);
  fake.cdpCalls.length = 0;
  fake.session.data.set("agent_navigations", { "7": Date.now() - 1 });
  fake.onEvent.fire({ tabId: 7 }, "Fetch.requestPaused", { requestId: "S1", request: { url: "https://evil.example/" } });
  await waitFor(() => fake.cdpCalls.some((c) => c.method === "Fetch.disable"));
  assert.equal(fake.cdpCalls[0]?.method, "Fetch.continueRequest");
});

test("a paused request without a decision within 2 s is failed", async () => {
  await linkedSession();
  fake.session.data.set("agent_navigations", { "7": Date.now() + 10_000 });
  const busy = gate();
  void serialized(() => busy.wait);
  try {
    const paused = Date.now();
    pauseFrame("D1", "https://example.com/next", "main");
    await waitFor(() => released(["D1"]).length === 1, 4_000);
    const waited = Date.now() - paused;
    assert.deepEqual(released(["D1"]), [["Fetch.failRequest", "D1"]]);
    assert.ok(waited >= 1_950 && waited < 2_900, `failed after ${waited} ms`);
  } finally {
    busy.release();
  }
});

test("a restarted worker fails a paused request when the main frame cannot be read, and decides one without a frame id", async () => {
  await linkedSession();
  fake.session.data.set("agent_navigations", { "7": Date.now() + 10_000 });
  fake.cdp.set("Page.getFrameTree", () => {
    throw new Error("No target with given id");
  });
  pauseFrame("B1", "https://example.com/next", "main");
  await waitFor(() => released(["B1"]).length === 1);
  assert.deepEqual(released(["B1"]), [["Fetch.failRequest", "B1"]]);
  fake.cdp.delete("Page.getFrameTree");
  fake.onEvent.fire({ tabId: 7 }, "Fetch.requestPaused", { requestId: "B2", request: { url: "https://evil.example/" }, resourceType: "Document" });
  await waitFor(() => released(["B2"]).length === 1);
  assert.deepEqual(released(["B2"]), [["Fetch.failRequest", "B2"]]);
  assert.deepEqual(session()?.consents, []);
});

test("openTab opens the link in an inactive tab without an opener, in the group, marked as the agent's; closeTab closes only such tabs", async () => {
  const desktop = await linkedSession();
  const groupId = fake.tabs.get(7)?.groupId;
  assert.deepEqual(await follow(desktop, "e103", "open_tab"), { result: { tab: "t2", origin: "https://example.com" }, error: null });
  assert.deepEqual(fake.createdTabs, [{ windowId: 1, active: false, url: "about:blank" }]);
  const opened = session()?.tabs.find((t) => t.ref === "t2");
  assert.ok(opened !== undefined);
  assert.equal(opened.openedByAgent, true);
  assert.equal(fake.tabs.get(opened.tabId)?.groupId, groupId);
  assert.equal(fake.tabs.get(opened.tabId)?.url, LINK_TARGET);
  assert.ok(fake.attached.has(opened.tabId));
  assert.deepEqual(session()?.offered, []);
  assert.equal(fake.tabs.get(7)?.url, "https://example.com/page");
  await waitFor(() => desktop.events.some((e) => e["kind"] === "tab.added" && e["tab"] === "t2"));
  assert.deepEqual(desktop.events.at(-1), { kind: "tab.added", tab: "t2", origin: "https://example.com", title: "", blocker: null });

  assert.deepEqual(await result(desktop, desktop.call("s1", "close_tab", "t1")), { result: null, error: "TAB_NOT_OPENED_BY_AGENT" });
  assert.ok(fake.tabs.has(7));
  assert.deepEqual(await result(desktop, desktop.call("s1", "close_tab", "t2")), { result: { tab: "t2" }, error: null });
  await waitFor(() => desktop.events.some((e) => e["kind"] === "tab.removed" && e["tab"] === "t2"));
  assert.ok(!fake.tabs.has(opened.tabId));
  assert.deepEqual(session()?.tabs.map((t) => t.ref), ["t1"]);
});

test("openTab whose navigation is refused closes the tab it created", async () => {
  const desktop = await linkedSession();
  fake.redirects.set(LINK_TARGET, "https://evil.example/");
  const before = fake.tabs.size;
  assert.deepEqual(await follow(desktop, "e103", "open_tab"), { result: null, error: "ORIGIN_NOT_ALLOWED" });
  assert.equal(fake.createdTabs.length, 1);
  await waitFor(() => fake.tabs.size === before);
  assert.deepEqual(session()?.tabs.map((t) => t.ref), ["t1"]);
  assert.ok(!desktop.events.some((e) => e["kind"] === "tab.added" && e["tab"] !== "t1"));
});

test("scroll sends one mouse wheel of 80 % of the viewport at its centre and answers the tab and origin", async () => {
  const desktop = await linkedSession();
  fake.cdp.set("Page.getLayoutMetrics", () => metrics());
  for (const [direction, deltaY] of [
    ["down", 40],
    ["up", -40],
  ] as const) {
    fake.cdpCalls.length = 0;
    assert.deepEqual(await result(desktop, desktop.call("s1", "scroll", "t1", null, { direction })), {
      result: { tab: "t1", origin: "https://example.com" },
      error: null,
    });
    const wheel = fake.cdpCalls.filter((c) => c.method === "Input.dispatchMouseEvent");
    assert.deepEqual(
      wheel.map((c) => c.params),
      [{ type: "mouseWheel", x: 50, y: 25, deltaX: 0, deltaY }],
    );
  }
});

async function actSession(showActions = true, capabilities: string[] = []): Promise<FakeDesktop> {
  const desktop = await browseSession({ level: "act", sites: BROWSE.sites }, capabilities);
  desktop.send("session.pages", { sensitive_pages: [], show_actions: showActions }, { session: "s1" });
  await waitFor(() => session()?.sensitivePages !== null);
  return desktop;
}

test("an act session runs the browse ops and keeps a tab that moves to an allowed site, as a browse session does", async () => {
  const desktop = await actSession();
  fake.cdp.set("Page.getLayoutMetrics", () => metrics());
  assert.deepEqual(await result(desktop, desktop.call("s1", "scroll", "t1", null, { direction: "down" })), {
    result: { tab: "t1", origin: "https://example.com" },
    error: null,
  });
  assert.deepEqual(await open(desktop, "https://docs.example.org/guide"), {
    result: { tab: "t1", origin: "https://docs.example.org" },
    error: null,
  });
  assert.equal(session()?.tabs[0]?.origin, "https://docs.example.org");
});

test("a view session answers BROWSE_DISABLED to every P2 op without touching Chrome", async () => {
  const desktop = await sessionWithTabs();
  fake.cdpCalls.length = 0;
  for (const [op, args] of [
    ["navigate", { link: "e1" }],
    ["navigate", { url: "https://example.com/" }],
    ["open_tab", { link: "e1" }],
    ["close_tab", {}],
    ["scroll", { direction: "down" }],
  ] as const) {
    assert.deepEqual(await result(desktop, desktop.call("s1", op, "t1", null, args)), { result: null, error: "BROWSE_DISABLED" }, op);
  }
  assert.deepEqual(fake.cdpCalls, []);
  assert.deepEqual(fake.createdTabs, []);
});

function scrollTriggers(run: () => Promise<void>): void {
  fake.cdp.set("Page.getLayoutMetrics", () => metrics());
  fake.cdp.set("Input.dispatchMouseEvent", async () => {
    await run();
    return {};
  });
}

function announce(url: string): void {
  if (fake.pageEnabled.has(7)) {
    fake.onEvent.fire({ tabId: 7 }, "Page.downloadWillBegin", { url, guid: "g", frameId: "main" });
  }
}

test("a download announced during scroll on a tab the agent never navigated is cancelled by its URL", async () => {
  const desktop = await linkedSession();
  assert.ok(!fake.pageEnabled.has(7));
  const outcomes: string[] = [];
  scrollTriggers(async () => {
    announce("https://cdn.other.example/report.zip");
    outcomes.push(await fake.download({ id: 1, url: "https://cdn.other.example/report.zip", referrer: "" }));
  });
  assert.deepEqual(await result(desktop, desktop.call("s1", "scroll", "t1", null, { direction: "down" })), {
    result: { tab: "t1", origin: "https://example.com" },
    error: null,
  });
  assert.deepEqual(outcomes, ["cancelled"]);
  assert.equal(fake.cdpCalls.find((c) => c.method !== "DOMSnapshot.captureSnapshot")?.method, "Page.enable");
});

test("a download announced by a session tab during a P2 op is cancelled, also a blob: one and every one with its URL", async () => {
  const desktop = await linkedSession();
  const outcomes: string[] = [];
  scrollTriggers(async () => {
    announce("blob:https://example.com/5f0c");
    announce("https://example.com/report.pdf");
    outcomes.push(await fake.download({ id: 1, url: "blob:https://example.com/5f0c", referrer: "" }));
    outcomes.push(await fake.download({ id: 2, url: "https://example.com/report.pdf", referrer: "https://example.com/" }));
    outcomes.push(await fake.download({ id: 3, url: "https://example.com/report.pdf", referrer: "https://other.example/" }));
    outcomes.push(await fake.download({ id: 4, url: "https://cdn.other.example/human.zip", referrer: "https://other.example/" }));
    outcomes.push(await fake.download({ id: 5, url: "https://cdn.example.net/x.zip", referrer: "https://example.com/page" }));
  });
  assert.deepEqual(await result(desktop, desktop.call("s1", "scroll", "t1", null, { direction: "down" })), {
    result: { tab: "t1", origin: "https://example.com" },
    error: null,
  });
  assert.deepEqual(outcomes, ["cancelled", "cancelled", "cancelled", "suggested", "cancelled"]);
  assert.deepEqual(fake.cancelled, [1, 2, 3, 5]);
  await waitFor(() => desktop.events.filter((e) => e["kind"] === "download.blocked").length === 4);
  assert.deepEqual(
    desktop.events.filter((e) => e["kind"] === "download.blocked").map((e) => e["tab"]),
    ["t1", "t1", "t1", null],
  );
  assert.equal(session()?.downloadBlocked, true);
  assert.doesNotMatch(JSON.stringify(desktop.received), /report\.pdf|5f0c|x\.zip/);
});

test("a download during a P2 op whose referrer is the site a held tab sits on is cancelled", async () => {
  const desktop = await linkedSession();
  assert.equal((await follow(desktop, "e103", "open_tab"))["error"], null);
  const agentTab = session()?.tabs.find((t) => t.ref === "t2")?.tabId;
  assert.ok(agentTab !== undefined);
  await moveByPage(agentTab, "https://docs.example.org/start");
  const outcomes: string[] = [];
  scrollTriggers(async () => {
    outcomes.push(await fake.download({ id: 1, url: "https://cdn.example.net/y.zip", referrer: "https://docs.example.org/start" }));
  });
  assert.equal((await result(desktop, desktop.call("s1", "scroll", "t1", null, { direction: "down" })))["error"], null);
  assert.deepEqual(outcomes, ["cancelled"]);
});

test("a download outside the window of a P2 op only gets its filename suggested, also with an announced URL", async () => {
  let now = 1_000_000;
  controller = testController({ now: () => now });
  const desktop = await linkedSession();
  announce("https://example.com/before.zip");
  assert.equal(await fake.download({ id: 1, url: "https://example.com/before.zip", referrer: "https://example.com/" }), "suggested");
  fake.cdp.set("Page.getLayoutMetrics", () => metrics());
  await result(desktop, desktop.call("s1", "scroll", "t1", null, { direction: "down" }));
  now += 1_999;
  announce("https://example.com/late.zip");
  assert.equal(await fake.download({ id: 2, url: "https://example.com/late.zip", referrer: "" }), "cancelled");
  now += 2;
  assert.equal(await fake.download({ id: 3, url: "https://example.com/late.zip", referrer: "https://example.com/" }), "suggested");
  assert.equal(await fake.download({ id: 4, url: "https://example.com/human.zip", referrer: "https://example.com/" }), "suggested");
  assert.deepEqual(fake.cancelled, [2]);
  const stored = fake.session.data.get("download_window") as { records: { url: string }[] };
  assert.deepEqual(stored.records.map((r) => r.url), ["https://example.com/late.zip"]);
});

test("a cold worker decides a download from the stored window: it answers asynchronously and cancels inside it", async () => {
  await linkedSession();
  fake.session.data.set("download_window", {
    until: Date.now() + 1_000,
    records: [{ url: "https://example.com/f.zip", tab: "t1", at: Date.now() }],
  });
  let returned: unknown = null;
  const suggest = (): void => undefined;
  returned = controller.determiningFilename({ id: 9, url: "https://example.com/f.zip", referrer: "" }, suggest);
  assert.equal(returned, true);
  await waitFor(() => fake.cancelled.includes(9));
});

test("Remove in the panel takes one tab out of the session: debugger off, out of the group, not offered, tab.removed", async () => {
  const desktop = await sessionWithTabs();
  const groupId = fake.tabs.get(8)?.groupId ?? -1;
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "remove_tab", tabId: 7 }), { ok: true, detail: "removed" });
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(desktop.events[2], { kind: "tab.removed", tab: "t1", origin: null, title: null, blocker: null });
  assert.ok(!fake.attached.has(7));
  assert.ok(fake.attached.has(8));
  assert.equal(fake.tabs.get(7)?.groupId, -1);
  assert.equal(fake.tabs.get(8)?.groupId, groupId);
  assert.deepEqual(
    session()?.tabs.map((t) => t.ref),
    ["t2"],
  );
  assert.deepEqual(session()?.offered, []);
  assert.deepEqual(await result(desktop, desktop.call("s1", "read_page", "t1")), {
    result: null,
    error: "TAB_NOT_IN_SESSION",
  });
});

test("Remove of the last tab ends the session and Remove of a tab outside the session is refused", async () => {
  const desktop = await sessionWithTabs();
  await assert.rejects(controller.handlePanelRequest({ cmd: "remove_tab", tabId: 99 }), /not in the session/);
  await controller.handlePanelRequest({ cmd: "remove_tab", tabId: 7 });
  await controller.handlePanelRequest({ cmd: "remove_tab", tabId: 8 });
  await waitFor(() => desktop.closes.length === 1);
  assert.deepEqual(desktop.closes, [{ session: "s1", reason: "tabs_closed" }]);
  assert.equal(session(), null);
  assert.equal(fake.attached.size, 0);
  await assert.rejects(controller.handlePanelRequest({ cmd: "remove_tab", tabId: 7 }), /not in the session/);
});

const ACT_PAGE = domSnapshot({
  url: "https://example.com/page",
  body: [
    ["A", { href: "/doc?key=HREF-SECRET-3", $id: 101 }, "Docs"],
    ["INPUT", { type: "password", "aria-label": "Password", $id: 43, $value: "hunter2" }],
    ["BUTTON", { $id: 31 }, "Save changes"],
  ],
});

test("read_page in an act session numbers links, buttons and fields, keeps them for the tab and reports the frame origins it read", async () => {
  const desktop = await actSession();
  fake.snapshots.set(7, ACT_PAGE);
  fake.frameTargets.set(7, [childFrame("S1", "https://docs.example.org/embed")]);
  fake.sessionSnapshots.set(
    "S1",
    domSnapshot({ url: "https://docs.example.org/embed", frameId: "F2", body: [["BUTTON", { $id: 5 }, "Embedded"]] }),
  );
  const read = (await result(desktop, desktop.call("s1", "read_page", "t1")))["result"] as Record<string, unknown>;
  assert.equal(read["text"], "[Docs](#e1) field [Password](#e2) [Save changes](#e3)\n[Frame 1: https://docs.example.org]\n[Embedded](#e4)");
  assert.deepEqual(read["frame_origins"], ["https://docs.example.org"]);
  const tab = session()?.tabs[0];
  assert.deepEqual(tab?.elements, [
    { ref: 1, frame: null, node: 101, link: true },
    { ref: 2, frame: null, node: 43, link: false },
    { ref: 3, frame: null, node: 31, link: false },
    { ref: 4, frame: "T-S1", node: 5, link: false },
  ]);
  assert.deepEqual(tab?.links, []);
  assert.deepEqual(tab?.passwordFields, [":43"]);
  assert.doesNotMatch(JSON.stringify(desktop.received), /hunter2|HREF-SECRET/);
  assert.deepEqual(await result(desktop, desktop.call("s1", "navigate", "t1", null, { link: "e3" })), { result: null, error: "STALE_REF" });
  assert.deepEqual(await follow(desktop, "e1"), { result: { tab: "t1", origin: "https://example.com" }, error: null });
  assert.equal(fake.tabs.get(7)?.url, "https://example.com/doc?key=HREF-SECRET-3");
});

test("read_page in a browse session keeps the stage 1 shape: no frame origins and backend node references", async () => {
  const desktop = await browseSession();
  fake.snapshots.set(7, ACT_PAGE);
  fake.frameTargets.set(7, [childFrame("S1", "https://docs.example.org/embed")]);
  fake.sessionSnapshots.set(
    "S1",
    domSnapshot({ url: "https://docs.example.org/embed", frameId: "F2", body: [["BUTTON", { $id: 5 }, "Embedded"]] }),
  );
  const read = (await result(desktop, desktop.call("s1", "read_page", "t1")))["result"] as Record<string, unknown>;
  assert.equal(read["text"], "[Docs](#e101)Save changes\n[Frame 1: https://docs.example.org]\nEmbedded");
  assert.ok(!("frame_origins" in read));
  assert.deepEqual(session()?.tabs[0]?.elements, []);
});

const SCREEN_PAGE_INPUT = { x: 6, y: 6, width: 28, height: 18 };
const SCREEN_PAGE_CANVAS = { x: 36, y: 6, width: 58, height: 38 };

function canvasPage(url = "https://example.com/page"): unknown {
  return frameShot(url, "MAIN", [["INPUT", [10, 10, 20, 10], 1], ["CANVAS", [40, 10, 50, 30], 2]]);
}

function zoomedMetrics(zoom: number, pageX = 0, pageY = 0, clientWidth = 100, clientHeight = 50, deviceScale = 1): unknown {
  const ratio = zoom * deviceScale;
  return {
    layoutViewport: { pageX: pageX * ratio, pageY: pageY * ratio, clientWidth: Math.round(clientWidth * ratio), clientHeight: Math.round(clientHeight * ratio) },
    cssLayoutViewport: { pageX, pageY, clientWidth, clientHeight },
    cssVisualViewport: { offsetX: 0, offsetY: 0, pageX, pageY, clientWidth, clientHeight, scale: 1, zoom },
  };
}

interface ScreenOptions {
  showActions?: boolean;
  capabilities?: string[];
}

async function screenSession(sites: string[], options: ScreenOptions = {}): Promise<FakeDesktop> {
  const desktop = await pairedAndReady({ capabilities: options.capabilities ?? ["act.screenshots"] });
  fake.addTab({ id: 7, active: true, url: "https://example.com/page", title: "Example page" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7, projectLabel: "speedwave" });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave", null, { level: "act", sites: BROWSE.sites });
  await waitFor(() => desktop.events.length === 1);
  const flags = sites.length === 0 ? {} : { work_from_screenshots: sites };
  desktop.send("session.pages", { sensitive_pages: [], show_actions: options.showActions ?? true, ...flags }, { session: "s1" });
  await waitFor(() => session()?.sensitivePages !== null);
  fake.cdp.set("DOMSnapshot.captureSnapshot", () => canvasPage());
  fake.cdp.set("Page.getLayoutMetrics", () => metrics());
  fake.cdp.set("Page.captureScreenshot", () => ({ data: SHOT_PNG }));
  showDocument("visible");
  return desktop;
}

function showDocument(state: "visible" | "hidden"): void {
  fake.cdp.set("DOM.getNodeForLocation", () => ({ backendNodeId: 1, frameId: "MAIN" }));
  fake.cdp.set("Page.createIsolatedWorld", () => ({ executionContextId: 5 }));
  fake.cdp.set("DOM.resolveNode", () => ({ object: { type: "object", objectId: "doc-1" } }));
  fake.cdp.set("Runtime.callFunctionOn", () => ({ result: { type: "string", value: state } }));
}

async function shoot(desktop: FakeDesktop, region?: [number, number, number, number]): Promise<Record<string, unknown>> {
  return result(desktop, desktop.call("s1", "screenshot", "t1", null, region === undefined ? {} : { region }));
}

function shotResult(res: Record<string, unknown>): Record<string, unknown> {
  assert.equal(res["error"], null, JSON.stringify(res));
  return res["result"] as Record<string, unknown>;
}

for (const showActions of [true, false]) {
  test(`a screenshot leaves the canvas and a plain form field of a page that works from screenshots unpainted, show_actions ${showActions}`, async () => {
    const desktop = await screenSession(["https://example.com"], { showActions });
    assert.equal(shotResult(await shoot(desktop))["masked"], 0);
    assert.deepEqual(canvas.painted[0], []);
  });
}

test("a password field a screenshot saw stays painted on the next screenshot after the page turned it into a text field", async () => {
  const desktop = await screenSession(["https://example.com"]);
  const field = (type: string): unknown =>
    domSnapshot({ url: "https://example.com/settings", frameId: "MAIN", body: [["INPUT", { type, name: "secret", $id: 9, $box: "10,10,30,5" }]] });
  fake.cdp.set("DOMSnapshot.captureSnapshot", () => field("password"));
  assert.equal(shotResult(await shoot(desktop))["masked"], 1);
  fake.cdp.set("DOMSnapshot.captureSnapshot", () => field("text"));
  assert.equal(shotResult(await shoot(desktop))["masked"], 1);
  assert.deepEqual(session()?.tabs[0]?.passwordFields, [":9"]);
});

async function sendPages(desktop: FakeDesktop, sites: string[], showActions = true): Promise<void> {
  desktop.send("session.pages", { sensitive_pages: [], show_actions: showActions, work_from_screenshots: sites }, { session: "s1" });
  await waitFor(() => session()?.screenshotSites.join() === sites.join() && session()?.showActions === showActions);
}

test("a screenshot paints the canvas of a page whose site does not work from screenshots", async () => {
  const desktop = await screenSession([]);
  for (const [sites, showActions] of [
    [[], true],
    [["https://docs.example.org"], true],
    [["https://docs.example.org"], false],
  ] as const) {
    await sendPages(desktop, [...sites], showActions);
    canvas.painted.length = 0;
    shotResult(await shoot(desktop));
    assert.deepEqual(canvas.painted[0], [SCREEN_PAGE_INPUT, SCREEN_PAGE_CANVAS], `${sites.join()} ${showActions}`);
  }
});

for (const [zoom, scale] of [
  [0.9, 1],
  [1, 1],
  [1.25, 1],
  [0.9, 2],
  [1, 2],
  [1.25, 2],
] as const) {
  test(`at tab zoom ${zoom} and screen scale ${scale} the clip covers the visual viewport and the mask lands on the fields`, async () => {
    const desktop = await screenSession([]);
    const ratio = zoom * scale;
    fake.cdp.set("Page.getLayoutMetrics", () => zoomedMetrics(zoom, 20, 40, 100, 50, scale));
    fake.cdp.set("DOMSnapshot.captureSnapshot", () =>
      frameShot("https://example.com/page", "MAIN", [["INPUT", [30 * ratio, 50 * ratio, 20 * ratio, 10 * ratio], 1]], [20 * ratio, 40 * ratio]),
    );
    canvas.width = Math.round(100 * zoom * scale);
    canvas.height = Math.round(50 * zoom * scale);
    shotResult(await shoot(desktop));
    const clip = fake.cdpCalls.find((c) => c.method === "Page.captureScreenshot")?.params["clip"];
    assert.deepEqual(clip, { x: 20 * zoom, y: 40 * zoom, width: 100 * zoom, height: 50 * zoom, scale: 1 });
    const [perX, perY] = [canvas.width / 100, canvas.height / 50];
    assert.deepEqual(canvas.painted[0], [
      {
        x: Math.floor(6 * perX),
        y: Math.floor(6 * perY),
        width: Math.ceil(34 * perX) - Math.floor(6 * perX),
        height: Math.ceil(24 * perY) - Math.floor(6 * perY),
      },
    ]);
  });
}

test("a screenshot whose layout metrics lack the device-pixel layout viewport is CAPTURE_FAILED and sends no image", async () => {
  const desktop = await screenSession([]);
  fake.cdp.set("Page.getLayoutMetrics", () => {
    const { cssLayoutViewport, cssVisualViewport } = zoomedMetrics(1) as Record<string, unknown>;
    return { cssLayoutViewport, cssVisualViewport };
  });
  assert.deepEqual(await shoot(desktop), { result: null, error: "CAPTURE_FAILED" });
  assert.deepEqual(canvas.painted, []);
});

test("a screenshot is scaled down to at most 1568 px on the long side and 1568 tiles of 28 px", async () => {
  const desktop = await screenSession([]);
  for (const [full, sent] of [
    [[3024, 1716], [1447, 821]],
    [[1920, 993], [1506, 779]],
    [[993, 1920], [779, 1506]],
    [[4000, 200], [1568, 78]],
    [[800, 600], [800, 600]],
  ] as const) {
    canvas.width = full[0];
    canvas.height = full[1];
    const res = shotResult(await shoot(desktop));
    assert.deepEqual([res["width"], res["height"]], sent, full.join("x"));
    assert.deepEqual(canvas.encoded.at(-1), { from: { x: 0, y: 0, width: full[0], height: full[1] }, to: { width: sent[0], height: sent[1] } });
  }
  assert.deepEqual(canvas.events.slice(0, 3), ["decode", "paint", "encode"]);
});

test("a screenshot lists the origins of the frames it shows unpainted", async () => {
  const desktop = await frameShotSetup("act", [], ["act.screenshots"]);
  assert.deepEqual(shotResult(await shoot(desktop))["frame_origins"], ["https://docs.example.org"]);
});

test("a Desktop that does not announce working from screenshots gets a screenshot without frame origins and stays linked", async () => {
  const desktop = await frameShotSetup();
  const shot = shotResult(await shoot(desktop));
  assert.equal(shot["masked"], 2);
  assert.ok(!("frame_origins" in shot));
  assert.equal(status().state, "ready");
});

test("a screenshot lists no frame that it paints whole or that lies outside the viewport", async () => {
  const declined = await frameShotSetup("act", ["https://docs.example.org"], ["act.screenshots"]);
  assert.ok(!("frame_origins" in shotResult(await shoot(declined))));
  fake.session.data.set("session", { ...session(), denied: [] });
  fake.snapshots.set(7, frameShot("https://example.com/page", "MAIN", [["IFRAME", [40, 200, 50, 30], 50]]));
  fake.cdp.set("DOM.getBoxModel", () => borderBox(40, 200, 50, 30));
  assert.ok(!("frame_origins" in shotResult(await shoot(declined))));
});

test("a region of the last screenshot comes from a new capture at full resolution, enlarged to the image limits, and keeps the coordinate frame", async () => {
  const desktop = await screenSession([]);
  fake.cdp.set("Page.getLayoutMetrics", () => zoomedMetrics(1, 0, 0, 1568, 784));
  canvas.width = 3136;
  canvas.height = 1568;
  const full = shotResult(await shoot(desktop));
  assert.deepEqual([full["width"], full["height"]], [1568, 784]);
  const region = shotResult(await shoot(desktop, [100, 50, 300, 150]));
  assert.deepEqual([region["width"], region["height"]], [1568, 784]);
  assert.deepEqual(canvas.encoded.at(-1), { from: { x: 200, y: 100, width: 400, height: 200 }, to: { width: 1568, height: 784 } });
  assert.equal(fake.cdpCalls.filter((c) => c.method === "Page.captureScreenshot").length, 2);
  assert.equal(canvas.painted.length, 2);
  shotResult(await shoot(desktop, [1000, 600, 1568, 784]));
  assert.deepEqual(canvas.encoded.at(-1), { from: { x: 2000, y: 1200, width: 1136, height: 368 }, to: { width: 1568, height: 508 } });
  shotResult(await shoot(desktop, [0, 0, 1568, 784]));
  assert.deepEqual(canvas.encoded.at(-1), { from: { x: 0, y: 0, width: 3136, height: 1568 }, to: { width: 1568, height: 784 } });
  shotResult(await shoot(desktop, [0, 0, 560, 546]));
  assert.deepEqual(canvas.encoded.at(-1), { from: { x: 0, y: 0, width: 1120, height: 1092 }, to: { width: 1120, height: 1092 } });
});

test("a region of a screenshot on a 1x screen is enlarged although the whole screenshot is not", async () => {
  const desktop = await screenSession([]);
  const full = shotResult(await shoot(desktop));
  assert.deepEqual([full["width"], full["height"]], [100, 50]);
  const region = shotResult(await shoot(desktop, [0, 0, 50, 25]));
  assert.deepEqual([region["width"], region["height"]], [1568, 784]);
  shotResult(await shoot(desktop, [10, 10, 11, 11]));
  assert.deepEqual(canvas.encoded.at(-1), { from: { x: 10, y: 10, width: 1, height: 1 }, to: { width: 1092, height: 1092 } });
});

test("a region of a page that works from screenshots leaves the canvas and a plain field unpainted like the whole screenshot", async () => {
  const desktop = await screenSession(["https://example.com"]);
  shotResult(await shoot(desktop));
  assert.equal(shotResult(await shoot(desktop, [0, 0, 100, 50]))["masked"], 0);
  assert.deepEqual(canvas.painted, [[], []]);
});

test("a screenshot of a settings form on a page that works from screenshots shows the checkbox and text field and paints the token and password fields", async () => {
  const desktop = await screenSession(["https://example.com"]);
  fake.cdp.set("DOMSnapshot.captureSnapshot", () =>
    domSnapshot({
      url: "https://example.com/settings",
      frameId: "MAIN",
      body: [
        ["INPUT", { type: "text", "aria-label": "Merge request title template", $id: 1, $box: "10,10,30,5" }],
        ["INPUT", { type: "checkbox", "aria-label": "Squash commits", $id: 2, $box: "10,20,5,5", $checked: true }],
        ["INPUT", { type: "text", "aria-label": "Trigger token", $id: 3, $box: "50,10,30,5", $value: "glpat-" + "abcdefghijklmnopqrstuvwxyz" }],
        ["INPUT", { type: "password", "aria-label": "Current password", $id: 4, $box: "50,30,30,5" }],
      ],
    }),
  );
  assert.equal(shotResult(await shoot(desktop))["masked"], 2);
  assert.deepEqual(canvas.painted[0], [
    { x: 46, y: 6, width: 38, height: 13 },
    { x: 46, y: 26, width: 38, height: 13 },
  ]);
  assert.doesNotMatch(JSON.stringify(desktop.received), /glpat/);
  await sendPages(desktop, []);
  canvas.painted.length = 0;
  assert.equal(shotResult(await shoot(desktop))["masked"], 4);
});

test("a region without a screenshot of the tab, or outside its image, is refused before Chrome is touched", async () => {
  const desktop = await screenSession([]);
  const before = fake.cdpCalls.length;
  assert.deepEqual(await shoot(desktop, [0, 0, 10, 10]), { result: null, error: "SCREENSHOT_OUTDATED" });
  assert.deepEqual(fake.cdpCalls.slice(before).map((c) => c.method), []);
  shotResult(await shoot(desktop));
  const taken = fake.cdpCalls.length;
  for (const region of [
    [50, 20, 101, 40],
    [50, 20, 60, 51],
  ] as [number, number, number, number][]) {
    assert.deepEqual(await shoot(desktop, region), { result: null, error: "SCREENSHOT_OUTDATED" }, region.join());
  }
  assert.equal(fake.cdpCalls.length, taken);
  shotResult(await shoot(desktop, [0, 0, 100, 50]));
});

test("a change of the layout metrics since the last screenshot drops its coordinate frame", async () => {
  const desktop = await screenSession([]);
  shotResult(await shoot(desktop));
  fake.cdp.set("Page.getLayoutMetrics", () => metrics(30));
  assert.deepEqual(await shoot(desktop, [0, 0, 10, 10]), { result: null, error: "SCREENSHOT_OUTDATED" });
  fake.cdp.set("Page.getLayoutMetrics", () => metrics());
  assert.deepEqual(await shoot(desktop, [0, 0, 10, 10]), { result: null, error: "SCREENSHOT_OUTDATED" });
  shotResult(await shoot(desktop));
  shotResult(await shoot(desktop, [0, 0, 10, 10]));
});

test("another document in the tab since the last screenshot drops its coordinate frame even when the metrics stay the same", async () => {
  const desktop = await screenSession([]);
  for (const [name, change, undo] of [
    ["address", () => fake.cdp.set("DOMSnapshot.captureSnapshot", () => canvasPage("https://example.com/other")), () => fake.cdp.set("DOMSnapshot.captureSnapshot", () => canvasPage())],
    ["origin", () => fake.cdp.set("DOMSnapshot.captureSnapshot", () => canvasPage("https://docs.example.org/page")), () => fake.cdp.set("DOMSnapshot.captureSnapshot", () => canvasPage())],
    ["loader", () => fake.frameTrees.set("7", { frameTree: { frame: { id: "main", loaderId: "L2" } } }), () => fake.frameTrees.delete("7")],
  ] as const) {
    shotResult(await shoot(desktop));
    shotResult(await shoot(desktop, [0, 0, 10, 10]));
    change();
    assert.deepEqual(await shoot(desktop, [0, 0, 10, 10]), { result: null, error: "SCREENSHOT_OUTDATED" }, name);
    undo();
    assert.deepEqual(await shoot(desktop, [0, 0, 10, 10]), { result: null, error: "SCREENSHOT_OUTDATED" }, `${name} undone`);
  }
});

test("a screenshot whose frame tree names no loader keeps no coordinate frame", async () => {
  const desktop = await screenSession([]);
  fake.frameTrees.set("7", { frameTree: { frame: { id: "main" } } });
  shotResult(await shoot(desktop));
  assert.deepEqual(await shoot(desktop, [0, 0, 10, 10]), { result: null, error: "SCREENSHOT_OUTDATED" });
});

test("the agent's own scroll drops the coordinate frame of the tab even when the metrics stay the same", async () => {
  const desktop = await screenSession([]);
  shotResult(await shoot(desktop));
  assert.equal((await result(desktop, desktop.call("s1", "scroll", "t1", null, { direction: "down" })))["error"], null);
  assert.deepEqual(await shoot(desktop, [0, 0, 10, 10]), { result: null, error: "SCREENSHOT_OUTDATED" });
});

function focusEmulation(): string[] {
  return fake.cdpCalls.flatMap((c) => {
    if (c.method === "Emulation.setFocusEmulationEnabled") {
      return [`emulation ${String(c.params["enabled"])}`];
    }
    return c.method === "Page.captureScreenshot" || c.method === "Page.bringToFront" ? [c.method] : [];
  });
}

test("a screenshot of an inactive tab of a page that works from screenshots is taken under focus emulation and leaves the person's active tab alone", async () => {
  const desktop = await screenSession(["https://example.com"]);
  fake.cdp.set("Emulation.setFocusEmulationEnabled", () => ({}));
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.active = false;
  shotResult(await shoot(desktop));
  assert.deepEqual(focusEmulation(), ["emulation true", "Page.captureScreenshot", "emulation false"]);
  assert.equal(tab.active, false);
  assert.equal(fake.cdpCalls.filter((c) => c.method === "Page.bringToFront").length, 0);
});

test("a screenshot of a page that works from screenshots in a minimised window is taken under focus emulation", async () => {
  const desktop = await screenSession(["https://example.com"]);
  fake.cdp.set("Emulation.setFocusEmulationEnabled", () => ({}));
  fake.windows.set(1, { id: 1, state: "minimized" });
  shotResult(await shoot(desktop));
  assert.deepEqual(focusEmulation(), ["emulation true", "Page.captureScreenshot", "emulation false"]);
  assert.equal(fake.windows.get(1)?.state, "minimized");
});

test("a screenshot of the active tab of a covered window, on a page that works from screenshots, is taken under focus emulation", async () => {
  const desktop = await screenSession(["https://example.com"]);
  fake.cdp.set("Emulation.setFocusEmulationEnabled", () => ({}));
  showDocument("hidden");
  shotResult(await shoot(desktop));
  assert.deepEqual(focusEmulation(), ["Page.captureScreenshot", "emulation true", "Page.captureScreenshot", "emulation false"]);
  assert.equal(fake.tabs.get(7)?.active, true);
  const asked = fake.cdpCalls.find((c) => c.method === "Runtime.callFunctionOn");
  assert.deepEqual(asked?.params["objectId"], "doc-1");
});

test("a covered window of a page that does not work from screenshots is captured as before", async () => {
  const desktop = await screenSession(["https://docs.example.org"]);
  showDocument("hidden");
  shotResult(await shoot(desktop));
  assert.deepEqual(focusEmulation(), ["Page.captureScreenshot"]);
});

test("a session where no site works from screenshots does not ask the page whether it is visible", async () => {
  const desktop = await screenSession([]);
  showDocument("hidden");
  shotResult(await shoot(desktop));
  assert.ok(!fake.cdpCalls.some((c) => c.method === "Runtime.callFunctionOn" || c.method === "Page.createIsolatedWorld"));
});

test("a background screenshot of a page that left the flagged site during the pause is TAB_NOT_VISIBLE and sends no image", async () => {
  const desktop = await screenSession(["https://example.com"]);
  fake.cdp.set("Emulation.setFocusEmulationEnabled", (call) => {
    if (call.params["enabled"] === true) {
      fake.cdp.set("DOMSnapshot.captureSnapshot", () => canvasPage("https://docs.example.org/page"));
    }
    return {};
  });
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.active = false;
  assert.deepEqual(await shoot(desktop), { result: null, error: "TAB_NOT_VISIBLE" });
  assert.deepEqual(canvas.painted, []);
});

test("a visibility check that times out gives TIMEOUT instead of a capture in the background", async () => {
  controller = testController({ cdpTimeoutMs: 50 });
  const desktop = await screenSession(["https://example.com"]);
  fake.cdp.set("Runtime.callFunctionOn", () => new Promise(() => undefined));
  assert.deepEqual(await shoot(desktop), { result: null, error: "TIMEOUT" });
  assert.ok(!fake.cdpCalls.some((c) => c.method === "Emulation.setFocusEmulationEnabled"));
});

test("a background screenshot waits a second under focus emulation before it captures", async () => {
  const desktop = await screenSession(["https://example.com"]);
  let on = 0;
  let shot = 0;
  fake.cdp.set("Emulation.setFocusEmulationEnabled", (call) => {
    on = call.params["enabled"] === true ? Date.now() : on;
    return {};
  });
  fake.cdp.set("Page.captureScreenshot", () => {
    shot = Date.now();
    return { data: SHOT_PNG };
  });
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.active = false;
  shotResult(await shoot(desktop));
  assert.ok(shot - on >= 990, `${shot - on} ms`);
});

test("a view that changes once during the capture is captured again, and one that keeps changing is CAPTURE_FAILED after two tries", async () => {
  const desktop = await screenSession([]);
  let calls = 0;
  fake.cdp.set("Page.getLayoutMetrics", () => metrics(++calls === 2 ? 40 : 0));
  shotResult(await shoot(desktop));
  assert.equal(fake.cdpCalls.filter((c) => c.method === "Page.captureScreenshot").length, 2);
  const from = fake.cdpCalls.length;
  fake.cdp.set("Page.getLayoutMetrics", () => metrics(++calls % 2 === 0 ? 40 : 0));
  assert.deepEqual(await shoot(desktop), { result: null, error: "CAPTURE_FAILED" });
  assert.equal(fake.cdpCalls.slice(from).filter((c) => c.method === "Page.captureScreenshot").length, 2);
});

test("a tab of a page that works from screenshots that leaves the front during the capture is captured again in the background", async () => {
  const desktop = await screenSession(["https://example.com"]);
  fake.cdp.set("Emulation.setFocusEmulationEnabled", () => ({}));
  let shots = 0;
  fake.cdp.set("Page.captureScreenshot", () => {
    shots += 1;
    const tab = fake.tabs.get(7);
    assert.ok(tab !== undefined);
    tab.active = false;
    return { data: SHOT_PNG };
  });
  shotResult(await shoot(desktop));
  assert.deepEqual(focusEmulation(), ["Page.captureScreenshot", "emulation true", "Page.captureScreenshot", "emulation false"]);
  assert.equal(shots, 2);
});

test("a screenshot of a tab in front takes no focus emulation", async () => {
  const desktop = await screenSession(["https://example.com"]);
  shotResult(await shoot(desktop));
  assert.deepEqual(focusEmulation(), ["Page.captureScreenshot"]);
});

test("a background screenshot whose focus emulation cannot be turned on is TAB_NOT_VISIBLE and captures nothing", async () => {
  const desktop = await screenSession(["https://example.com"]);
  fake.cdpErrors.set("7:Emulation.setFocusEmulationEnabled", { code: -32000, message: "gone" });
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.active = false;
  assert.deepEqual(await shoot(desktop), { result: null, error: "TAB_NOT_VISIBLE" });
  assert.ok(!focusEmulation().includes("Page.captureScreenshot"));
});

test("a background screenshot whose capture fails still turns focus emulation off", async () => {
  const desktop = await screenSession(["https://example.com"]);
  fake.cdp.set("Emulation.setFocusEmulationEnabled", () => ({}));
  fake.cdpErrors.set("7:Page.captureScreenshot", { code: -32000, message: "boom" });
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.active = false;
  assert.deepEqual(await shoot(desktop), { result: null, error: "CAPTURE_FAILED" });
  assert.deepEqual(focusEmulation().at(-1), "emulation false");
});

test("a screenshot of an inactive tab whose page does not work from screenshots stays TAB_NOT_VISIBLE without focus emulation", async () => {
  const desktop = await screenSession([]);
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.active = false;
  for (const sites of [[], ["https://docs.example.org"]]) {
    await sendPages(desktop, sites);
    assert.deepEqual(await shoot(desktop), { result: null, error: "TAB_NOT_VISIBLE" }, sites.join());
  }
  assert.deepEqual(focusEmulation(), []);
});

test("a frame of a site that works from screenshots counts for a background screenshot of its tab", async () => {
  const desktop = await frameShotSetup();
  desktop.send("session.pages", { sensitive_pages: [], show_actions: true, work_from_screenshots: ["https://docs.example.org"] }, { session: "s1" });
  await waitFor(() => session()?.screenshotSites.length === 1);
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.active = false;
  fake.cdp.set("Emulation.setFocusEmulationEnabled", () => ({}));
  shotResult(await shoot(desktop));
  assert.deepEqual(focusEmulation(), ["emulation true", "Page.captureScreenshot", "emulation false"]);
});

test("a frame of a site that works from screenshots that the read rule does not let through, or an ad frame, does not count for a background screenshot of its tab", async () => {
  const desktop = await frameShotSetup("act", ["https://docs.example.org"]);
  await sendPages(desktop, ["https://docs.example.org"]);
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.active = false;
  assert.deepEqual(await shoot(desktop), { result: null, error: "TAB_NOT_VISIBLE" }, "declined");
  fake.session.data.set("session", { ...session(), denied: [] });
  fake.frameTrees.set("S1", { frameTree: { frame: { id: "T-S1", adFrameStatus: { adFrameType: "root" } } } });
  assert.deepEqual(await shoot(desktop), { result: null, error: "TAB_NOT_VISIBLE" }, "ad");
  assert.deepEqual(focusEmulation(), []);
});

async function blockedCapture(desktop: FakeDesktop): Promise<Record<string, unknown>> {
  fake.cdpErrors.set("7:Page.captureScreenshot", { code: -32000, message: "Screenshot capture is restricted by policy." });
  return shoot(desktop);
}

test("a capture that the browser's policy blocks gives SCREENSHOT_BLOCKED_BY_BROWSER_POLICY, another capture error CAPTURE_FAILED", async () => {
  const desktop = await screenSession([]);
  assert.deepEqual(await blockedCapture(desktop), { result: null, error: "SCREENSHOT_BLOCKED_BY_BROWSER_POLICY" });
  fake.cdpErrors.delete("7:Page.captureScreenshot");
  fake.cdp.set("Page.captureScreenshot", () => {
    throw new Error(JSON.stringify({ code: -32000, message: "Unable to capture screenshot" }));
  });
  assert.deepEqual(await shoot(desktop), { result: null, error: "CAPTURE_FAILED" });
});

test("a Desktop that does not announce working from screenshots gets CAPTURE_FAILED for a capture the browser's policy blocks", async () => {
  const desktop = await screenSession([], { capabilities: [] });
  assert.deepEqual(await blockedCapture(desktop), { result: null, error: "CAPTURE_FAILED" });
  assert.equal(status().state, "ready");
});

function pinchedMetrics(): unknown {
  const viewport = { pageX: 0, pageY: 0, clientWidth: 100, clientHeight: 50 };
  return { layoutViewport: viewport, cssLayoutViewport: viewport, cssVisualViewport: { ...viewport, offsetX: 0, offsetY: 0, scale: 1.5, zoom: 1 } };
}

test("a pinch-zoomed page gets its screenshot while its site does not work from screenshots, and SCREENSHOT_OUTDATED once it does", async () => {
  const desktop = await screenSession([]);
  fake.cdp.set("Page.getLayoutMetrics", () => pinchedMetrics());
  assert.equal(shotResult(await shoot(desktop))["width"], 100);
  await sendPages(desktop, ["https://docs.example.org"]);
  assert.equal(shotResult(await shoot(desktop))["width"], 100);
  await sendPages(desktop, ["https://docs.example.org", "https://example.com"]);
  assert.deepEqual(await shoot(desktop), { result: null, error: "SCREENSHOT_OUTDATED" });
  await sendPages(desktop, []);
  shotResult(await shoot(desktop));
});

test("a Desktop that does not announce working from screenshots gets CAPTURE_FAILED for an outdated screenshot and stays linked", async () => {
  const desktop = await screenSession(["https://example.com"], { capabilities: [] });
  assert.deepEqual(await shoot(desktop, [0, 0, 10, 10]), { result: null, error: "CAPTURE_FAILED" });
  fake.cdp.set("Page.getLayoutMetrics", () => pinchedMetrics());
  assert.deepEqual(await shoot(desktop), { result: null, error: "CAPTURE_FAILED" });
  assert.equal(status().state, "ready");
});
