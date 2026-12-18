import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { checkTarget, decideConsent } from "../src/sw/consent.ts";
import type { SessionEnv } from "../src/sw/session.ts";
import type { SessionState } from "../src/shared/types.ts";
import { installFakeChrome, type FakeChrome } from "./support/fake-chrome.ts";

let fake: FakeChrome;
const sent: unknown[] = [];
const env: SessionEnv = {
  link: {
    isReady: true,
    requestSession: async () => undefined,
    sendEvent: async (_session, body) => {
      sent.push(body);
    },
    sendSessionClose: async () => undefined,
  },
  clock: { setTimeout: () => 0, clearTimeout: () => undefined },
  halted: () => undefined,
};

function store(mode: "list" | "ask", rules: string[], extra: Partial<SessionState> = {}): void {
  const session: SessionState = {
    id: "s1",
    projectLabel: "speedwave",
    level: "browse",
    sites: { mode, rules },
    groupId: 1,
    nextRef: 2,
    tabs: [],
    offered: [],
    halted: false,
    stoppedBy: null,
    denied: [],
    consents: [],
    downloadBlocked: false,
    unsettledSites: [],
    sitesNotAdded: [],
    ...extra,
  };
  fake.session.data.set("session", session);
}

function stored(): SessionState {
  return fake.session.data.get("session") as SessionState;
}

beforeEach(() => {
  fake = installFakeChrome();
  sent.length = 0;
});

test("a target that is not a web page or on the fixed denylist is ORIGIN_DENIED_FIXED whatever the rules", async () => {
  store("ask", ["*.google.com", "https://example.com"]);
  for (const url of [
    "chrome://settings",
    "file:///etc/passwd",
    "view-source:https://example.com/",
    "javascript:alert(1)",
    "data:text/html,x",
    "blob:https://example.com/1",
    "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda/panel.html",
    "https://accounts.google.com/signin",
    "http://accounts.google.com:8080/",
    "https://my.1password.com/",
  ]) {
    assert.equal(await checkTarget(url), "ORIGIN_DENIED_FIXED", url);
  }
  assert.deepEqual(stored().consents, []);
});

test("an allowed origin needs a first-use confirmation once per profile", async () => {
  store("list", ["https://example.com"]);
  assert.equal(await checkTarget("https://example.com/a"), "CONSENT_PENDING");
  assert.equal(await checkTarget("https://example.com/b"), "CONSENT_PENDING");
  assert.deepEqual(stored().consents, [{ origin: "https://example.com", mode: "first_use" }]);
  await decideConsent("https://example.com", true, env);
  assert.deepEqual(stored().consents, []);
  assert.deepEqual(fake.local.data.get("confirmed_origins"), ["https://example.com"]);
  assert.deepEqual(stored().sites.rules, ["https://example.com"]);
  assert.deepEqual(sent, [{ kind: "site.approved", tab: null, origin: "https://example.com", title: null, blocker: null }]);
  assert.equal(await checkTarget("https://example.com/c"), null);
  store("list", ["https://example.com"]);
  assert.equal(await checkTarget("https://example.com/c"), null, "the confirmation outlives the session");
});

test("in list mode an origin outside the rules is ORIGIN_NOT_ALLOWED without a consent", async () => {
  store("list", ["https://example.com"]);
  assert.equal(await checkTarget("https://other.example/"), "ORIGIN_NOT_ALLOWED");
  assert.equal(await checkTarget("http://example.com/"), "ORIGIN_NOT_ALLOWED");
  assert.deepEqual(stored().consents, []);
});

test("in ask mode a new origin waits for approval, an approval adds it to the cached rules and a decline is final for the session", async () => {
  store("ask", []);
  assert.equal(await checkTarget("https://new.example/x"), "CONSENT_PENDING");
  assert.equal(await checkTarget("https://other.example/x"), "CONSENT_PENDING");
  assert.deepEqual(stored().consents, [
    { origin: "https://new.example", mode: "ask" },
    { origin: "https://other.example", mode: "ask" },
  ]);
  await decideConsent("https://new.example", true, env);
  assert.deepEqual(stored().sites, { mode: "ask", rules: ["https://new.example"] });
  assert.equal(await checkTarget("https://new.example/y"), null);
  await decideConsent("https://other.example", false, env);
  assert.deepEqual(stored().denied, ["https://other.example"]);
  assert.equal(await checkTarget("https://other.example/y"), "CONSENT_DENIED");
  assert.deepEqual(stored().consents, []);
  assert.equal(sent.length, 1);
  await assert.rejects(decideConsent("https://other.example", true, env), /waiting for approval/);
});

test("in ask mode an origin no site rule can name, such as an IP address, is ORIGIN_NOT_ALLOWED without a consent", async () => {
  store("ask", []);
  for (const url of ["http://127.0.0.1:8080/", "https://[::1]/", "http://192.168.1.10/"]) {
    assert.equal(await checkTarget(url), "ORIGIN_NOT_ALLOWED", url);
  }
  assert.deepEqual(stored().consents, []);
});

test("at most 20 consents wait, the oldest goes first", async () => {
  store("ask", []);
  for (let i = 0; i < 25; i++) {
    assert.equal(await checkTarget(`https://s${i}.example/`), "CONSENT_PENDING");
  }
  const origins = stored().consents.map((c) => c.origin);
  assert.equal(origins.length, 20);
  assert.equal(origins[0], "https://s5.example");
  assert.equal(origins.at(-1), "https://s24.example");
});

test("no session gives NO_SESSION", async () => {
  assert.equal(await checkTarget("https://example.com/"), "NO_SESSION");
});
