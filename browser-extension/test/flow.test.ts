import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, test } from "node:test";
import { createController, type Controller, type ControllerDeps } from "../src/sw/controller.ts";
import { DESKTOP_HELLO_TIMEOUT_MS } from "../src/sw/link.ts";
import { generateEcdhKeyPair, randomBytes } from "../src/sw/crypto.ts";
import { CDP_COMMAND_TIMEOUT_MS, CDP_METHODS } from "../src/sw/debugger.ts";
import { serialized } from "../src/sw/session.ts";
import type { LinkStatus, SessionState } from "../src/shared/types.ts";
import { installFakeChrome, MemoryKeyStore, waitFor, type FakeChrome } from "./support/fake-chrome.ts";
import {
  FakeDesktop,
  HANDSHAKE_STEP_TIMEOUT_MS,
  ManualClock,
  type FakeDesktopOptions,
} from "./support/fake-desktop.ts";
import { sameHmacKey } from "./support/keys.ts";

const EXTENSION_ORIGIN = "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda/";
const snapshotSample: unknown = JSON.parse(
  readFileSync(new URL("./data/domsnapshot-sample.json", import.meta.url), "utf8"),
);

let fake: FakeChrome;
let keyStore: MemoryKeyStore;
let controller: Controller;

function testController(extra: Partial<ControllerDeps> = {}): Controller {
  return createController({
    channel: "dev",
    browser: { brand: "Google Chrome", major: 159 },
    keyStore,
    randomBytes,
    generateKeyPair: generateEcdhKeyPair,
    ...extra,
  });
}

beforeEach(() => {
  fake = installFakeChrome();
  keyStore = new MemoryKeyStore();
  controller = testController();
  fake.onRemoved.addListener((tabId) => void controller.tabRemoved(tabId));
  fake.onUpdated.addListener((tabId, change) => void controller.tabUpdated(tabId, change));
  fake.onDetach.addListener((source) => {
    if (source.tabId !== undefined) {
      void controller.debuggerDetached(source.tabId);
    }
  });
});

afterEach(async () => {
  while (controller.link !== null && !controller.link.isClosed) {
    await controller.link.close();
  }
  await serialized(async () => undefined);
});

function status(): LinkStatus {
  return (fake.session.data.get("link") as LinkStatus | undefined) ?? { state: "disconnected", code: null, error: null };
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
  await waitFor(() => status().state === "ready" && desktop.authenticated);
  return desktop;
}

function body(desktop: FakeDesktop, type: string): Record<string, unknown> {
  const frame = desktop.received.find((f) => f.type === type);
  assert.ok(frame !== undefined, `no ${type} frame`);
  return JSON.parse(frame.body) as Record<string, unknown>;
}

test("handshake fills ext.hello and an unpaired extension closes the connection instead of waiting for the gesture", async () => {
  await controller.start();
  const clock = new ManualClock();
  const desktop = latestDesktop({ clock });
  await waitFor(() => status().state === "unpaired" && !desktop.port.connected && desktop.received.length === 1);
  const hello = body(desktop, "ext.hello");
  assert.equal(hello["channel"], "dev");
  assert.equal(hello["pairing_id"], null);
  assert.deepEqual(hello["browser"], { brand: "Google Chrome", major: 159 });
  assert.deepEqual(hello["limits"], { max_frame_to_extension: 524288, max_frame_to_desktop: 8388608 });
  assert.match(String(hello["ext_install_id"]), /^[0-9a-f-]{36}$/);
  assert.equal(fake.local.data.get("ext_install_id"), hello["ext_install_id"]);
  assert.equal(desktop.received.length, 1, "nothing is sent before the person asks for pairing");
  clock.advance(HANDSHAKE_STEP_TIMEOUT_MS);
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.deepEqual(status(), { state: "unpaired", code: null, error: null });
  assert.ok(!desktop.sent.some((f) => f.type === "error"));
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
  assert.deepEqual(status(), { state: "disconnected", code: null, error: null });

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
  const link = controller.connect();
  const clock = new ManualClock();
  const second = latestDesktop({ clock, ignore: ["auth.hello"] }, first.pairings);
  await waitFor(() => second.received.some((f) => f.type === "auth.hello"));
  clock.advance(HANDSHAKE_STEP_TIMEOUT_MS);
  await waitFor(() => link.isClosed);
  assert.deepEqual(status(), { state: "disconnected", code: null, error: null });
  assert.ok(keyStore.key !== null);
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
  controller.connect();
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
  assert.deepEqual(status(), { state: "unpaired", code: null, error: code });
  assert.equal(keyStore.key, null);
}

test("pairing without an open Desktop window shows PAIRING_NOT_STARTED after Desktop closes the connection", async () => {
  await unpairedAndClosed();
  await controller.handlePanelRequest({ cmd: "pair" });
  const link = controller.link;
  const desktop = latestDesktop({ pairingWindowOpen: false });
  await waitFor(() => link?.isClosed === true && !desktop.port.connected);
  assert.deepEqual(status(), { state: "unpaired", code: null, error: "PAIRING_NOT_STARTED" });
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
  const link = controller.connect();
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
    const link = controller.connect();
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
  controller.connect();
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
  const link = controller.connect();
  const second = latestDesktop({ badProof: "auth.challenge" }, first.pairings);
  await waitFor(() => link.isClosed && !second.port.connected);
  assert.deepEqual(status(), { state: "failed", code: null, error: "AUTH_FAILED" });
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
  assert.deepEqual(status(), { state: "failed", code: null, error: "AUTH_FAILED" });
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
  const link = controller.connect();
  const desktop = latestDesktop(options, first.pairings);
  await waitFor(() => reached(desktop));
  frame(desktop);
  await waitFor(() => link.isClosed && desktop.errors.length > 0);
  assert.deepEqual(desktop.errors, ["BAD_FRAME"]);
  assert.deepEqual(status(), { state: "failed", code: null, error: "BAD_FRAME" });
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
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 }), {
    ok: true,
    detail: "session_requested",
  });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => desktop.events.length === 1);
  assert.deepEqual(desktop.events[0], { kind: "tab.added", tab: "t1", origin: "https://example.com", title: "Inbox" });
  const groupId = fake.tabs.get(7)?.groupId ?? -1;
  assert.equal(fake.groupTitles.get(groupId), "Speedwave: speedwave");
  assert.ok(fake.attached.has(7));
  assert.equal(session()?.tabs[0]?.ref, "t1");

  fake.addTab({ id: 8, url: "http://localhost:8080/a", title: "Local" });
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 8 }), { ok: true, detail: "added" });
  assert.equal(fake.tabs.get(8)?.groupId, groupId);
  await waitFor(() => desktop.events.length === 2);
  assert.deepEqual(desktop.events[1], { kind: "tab.added", tab: "t2", origin: "http://localhost:8080", title: "Local" });
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 8 }), {
    ok: true,
    detail: "already_in_session",
  });
});

test("Add this tab clicked again before session.open sends one session.request and adds every tab to the opened session", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true, url: "https://example.com/a", title: "A" });
  fake.addTab({ id: 8, url: "https://example.org/b", title: "B" });
  const answers = await Promise.all([
    controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 }),
    controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 }),
    controller.handlePanelRequest({ cmd: "add_tab", tabId: 8 }),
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
    { kind: "tab.added", tab: "t1", origin: "https://example.com", title: "A" },
    { kind: "tab.added", tab: "t2", origin: "https://example.org", title: "B" },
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
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.port.disconnect();
  await waitFor(() => status().state === "disconnected" && fake.session.data.get("pending_tabs") === undefined);
  controller.connect();
  const next = latestDesktop({}, desktop.pairings);
  await waitFor(() => next.authenticated && status().state === "ready");
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 }), {
    ok: true,
    detail: "session_requested",
  });
  await waitFor(() => next.sessionRequests === 1);
});

async function sessionWithTabs(): Promise<FakeDesktop> {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true, url: "https://example.com/page", title: "Example page" });
  fake.addTab({ id: 8, url: "https://docs.example.org/x", title: "Docs" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => desktop.events.length === 1);
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 8 });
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
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => desktop.events.length === 1);
  assert.deepEqual(desktop.events[0], { kind: "tab.added", tab: "t1", origin: "https://example.com", title: cut });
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
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => desktop.events.length === 1);
  assert.deepEqual(desktop.events[0], { kind: "tab.added", tab: "t1", origin: "https://example.com", title: "Inbox �" });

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
        "Srcdoc text [srcdoc link](#e201)",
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
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 });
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
  assert.deepEqual(desktop.events[2], { kind: "tab.removed", tab: "t2", origin: null, title: null });

  fake.addTab({ id: 10, url: "https://example.com/other", title: "Other" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 10 });
  await waitFor(() => desktop.events.length === 4);
  fake.setGroup(10, -1);
  await waitFor(() => desktop.events.length === 5);
  assert.deepEqual(desktop.events[4], { kind: "tab.removed", tab: "t3", origin: null, title: null });
  assert.ok(!fake.attached.has(10));

  fake.attached.delete(7);
  fake.onDetach.fire({ tabId: 7 }, "canceled_by_user");
  await waitFor(() => desktop.events.length === 6);
  assert.deepEqual(desktop.events[5], {
    kind: "debugger.detached",
    tab: "t1",
    origin: "https://example.com",
    title: null,
  });
  assert.equal(fake.tabs.get(7)?.groupId, -1);
  assert.deepEqual(session()?.tabs, []);
});

test("a navigation to another origin reports nav.navigated", async () => {
  const desktop = await sessionWithTabs();
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.url = "https://login.example.net/sso?token=abc";
  fake.onUpdated.fire(7, { status: "complete" });
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(desktop.events[2], {
    kind: "nav.navigated",
    tab: "t1",
    origin: "https://login.example.net",
    title: null,
  });
});

test("a navigation to an origin longer than Desktop accepts sends no event and read_page gives TAB_UNAVAILABLE", async () => {
  const desktop = await sessionWithTabs();
  const longUrl = `https://${"a".repeat(293)}/page`;
  const tab = fake.tabs.get(7);
  assert.ok(tab !== undefined);
  tab.url = longUrl;
  fake.onUpdated.fire(7, { status: "complete" });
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

test("session.close for the old session followed by session.open replaces the session", async () => {
  const desktop = await sessionWithTabs();
  desktop.send("session.close", { reason: "closed" }, { session: "s1" });
  desktop.openSession("s2", "speedwave");
  await waitFor(() => session()?.id === "s2");
  assert.deepEqual(session()?.tabs, []);
  assert.equal(fake.attached.size, 0);
  assert.equal(fake.tabs.get(7)?.groupId, -1);
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 }), { ok: true, detail: "added" });
  await waitFor(() => desktop.events.length === 3);
  assert.deepEqual(desktop.events[2], { kind: "tab.added", tab: "t1", origin: "https://example.com", title: "Example page" });
  assert.equal(desktop.received.filter((f) => f.type === "event").at(-1)?.session, "s2");
  assert.deepEqual(await result(desktop, desktop.call("s1", "list_tabs", null)), { result: null, error: "NO_SESSION" });
  assert.equal(status().state, "ready");
});

test("a pending tab is added when session.open follows session.close for a stale session", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true, url: "https://example.com/page", title: "Example page" });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.send("session.close", { reason: "closed" }, { session: "s0" });
  desktop.openSession("s1", "speedwave");
  await waitFor(() => desktop.events.length === 1);
  assert.equal(session()?.id, "s1");
  assert.deepEqual(desktop.events[0], { kind: "tab.added", tab: "t1", origin: "https://example.com", title: "Example page" });
  assert.equal(status().state, "ready");
});

test("losing the connection ends the session and reports it in the next ext.hello", async () => {
  const desktop = await sessionWithTabs();
  desktop.port.disconnect();
  await waitFor(() => session() === null && status().state === "disconnected");
  assert.equal(fake.attached.size, 0);
  assert.equal(fake.tabs.get(7)?.groupId, -1);
  controller.connect();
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
  const stalledLink = controller.connect();
  const stalled = latestDesktop({ ignore: ["auth.hello"] }, desktop.pairings);
  await waitFor(() => stalled.received.some((f) => f.type === "auth.hello"));
  assert.deepEqual(body(stalled, "ext.hello")["lost_sessions"], ["s1"]);
  assert.deepEqual(fake.session.data.get("lost_sessions"), ["s1"]);
  stalled.port.disconnect();
  await waitFor(() => stalledLink.isClosed);
  controller.connect();
  const next = latestDesktop({}, desktop.pairings);
  await waitFor(() => next.authenticated && status().state === "ready");
  assert.deepEqual(body(next, "ext.hello")["lost_sessions"], ["s1"]);
  await waitFor(() => (fake.session.data.get("lost_sessions") as string[]).length === 0);
});

test("NO_PROJECT from Desktop clears the pending tab and shows the code", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true });
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.send("error", { code: "NO_PROJECT" });
  await waitFor(() => status().error === "NO_PROJECT");
  assert.equal(fake.session.data.get("pending_tabs"), undefined);
  assert.equal(status().state, "ready");
  assert.deepEqual(await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 }), {
    ok: true,
    detail: "session_requested",
  });
  await waitFor(() => desktop.sessionRequests === 2);
});

test("pairing with the fixture keys and nonces shows the fixture code and stores the fixture K", async () => {
  const vector = JSON.parse(
    readFileSync(new URL("../protocol/fixtures/crypto-v1.json", import.meta.url), "utf8"),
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
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => desktop.events.length === 1);
  await assert.rejects(controller.handlePanelRequest({ cmd: "add_tab", tabId: 8 }), /Only web pages/);
  assert.equal(fake.tabs.get(8)?.groupId, -1);
  assert.ok(!fake.attached.has(8));
  assert.equal(session()?.tabs.length, 1);
});

test("a failed attach on session.open keeps the connection and shows TAB_UNAVAILABLE", async () => {
  const desktop = await pairedAndReady();
  fake.addTab({ id: 7, active: true });
  fake.attached.add(7);
  await controller.handlePanelRequest({ cmd: "add_tab", tabId: 7 });
  await waitFor(() => desktop.sessionRequests === 1);
  desktop.openSession("s1", "speedwave");
  await waitFor(() => status().error === "TAB_UNAVAILABLE");
  assert.equal(status().state, "ready");
  assert.equal(fake.tabs.get(7)?.groupId, -1);
  assert.deepEqual(session()?.tabs, []);
  assert.deepEqual(await result(desktop, desktop.call("s1", "list_tabs", null)), { result: { tabs: [] }, error: null });
});
