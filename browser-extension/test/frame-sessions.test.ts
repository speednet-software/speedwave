import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { onCdpEvent, type CdpEvent } from "../src/sw/debugger.ts";
import { adFrames, AUTO_ATTACH, FrameSessions } from "../src/sw/frame-sessions.ts";
import { installFakeChrome, type FakeChrome } from "./support/fake-chrome.ts";

let fake: FakeChrome;
let frames: FrameSessions;

beforeEach(() => {
  fake = installFakeChrome();
  fake.addTab({ id: 7 });
  fake.attached.add(7);
  frames = new FrameSessions(200);
  onCdpEvent((tabId, event) => frames.handle(tabId, event));
});

function frame(sessionId: string, parent: string | null, type = "iframe") {
  return { sessionId, targetId: `T-${sessionId}`, type, url: `https://example.com/${sessionId}`, parent };
}

test("adFrames collects root and child ad frames from the whole tree of every target and skips trees it cannot read", async () => {
  fake.frameTrees.set("7", {
    frameTree: {
      frame: { id: "main", adFrameStatus: { adFrameType: "none" } },
      childFrames: [
        { frame: { id: "ad-root", adFrameStatus: { adFrameType: "root" } }, childFrames: [{ frame: { id: "ad-child", adFrameStatus: { adFrameType: "child" } } }] },
        { frame: { id: "plain" } },
        { frame: null },
      ],
    },
  });
  fake.frameTrees.set("S1", { frameTree: "x" });
  fake.frameTrees.set("S2", { frameTree: { frame: { id: "ad-s2", adFrameStatus: { adFrameType: "root" } } } });
  fake.cdpErrors.set("S3:Page.getFrameTree", { code: -32000, message: "Internal error" });
  const targets = [{ tabId: 7 }, ...["S1", "S2", "S3"].map((sessionId) => ({ tabId: 7, sessionId }))];
  assert.deepEqual([...(await adFrames(targets, 200))], ["ad-root", "ad-child", "ad-s2"]);
});

test("arm turns auto-attach off and on for the tab, then arms every iframe session it reports, recursively", async () => {
  fake.frameTargets.set(7, [frame("S1", null), frame("S2", "S1"), frame("W1", null, "worker")]);
  await frames.arm(7);
  assert.deepEqual(
    fake.cdpCalls.map((c) => [c.sessionId ?? null, c.method, c.params["autoAttach"]]),
    [
      [null, "Target.setAutoAttach", false],
      [null, "Target.setAutoAttach", true],
      ["S1", "Target.setAutoAttach", true],
      ["S2", "Target.setAutoAttach", true],
    ],
  );
  assert.deepEqual(fake.cdpCalls[1]?.params, AUTO_ATTACH);
  assert.deepEqual(
    frames.list(7).map((s) => [s.sessionId, s.parent]),
    [
      ["S1", null],
      ["S2", "S1"],
    ],
  );
});

test("arm waits until every child session is armed, and a child that fails does not fail the read", async () => {
  fake.frameTargets.set(7, [frame("S1", null), frame("S2", null)]);
  fake.cdpErrors.set("S2:Target.setAutoAttach", { code: -32001, message: "Session with given id not found." });
  let release = (): void => undefined;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  let armed = false;
  fake.cdp.set("Target.setAutoAttach", async (call) => {
    if (call.sessionId === "S1") {
      await gate;
      armed = true;
      return {};
    }
    if (call.params["autoAttach"] === true && call.sessionId === undefined) {
      for (const target of fake.frameTargets.get(7) ?? []) {
        fake.onEvent.fire({ tabId: 7 }, "Target.attachedToTarget", {
          sessionId: target.sessionId,
          targetInfo: { targetId: target.targetId, type: target.type, url: target.url },
        });
      }
    }
    return {};
  });
  const arming = frames.arm(7).then(() => armed);
  await new Promise((resolve) => setTimeout(resolve, 10));
  release();
  assert.equal(await arming, true);
  assert.equal(frames.list(7).length, 2);
});

test("detachedFromTarget removes the session; forget and clear drop the tab's sessions", async () => {
  fake.frameTargets.set(7, [frame("S1", null), frame("S2", null)]);
  await frames.arm(7);
  fake.onEvent.fire({ tabId: 7 }, "Target.detachedFromTarget", { sessionId: "S1" });
  assert.deepEqual(
    frames.list(7).map((s) => s.sessionId),
    ["S2"],
  );
  frames.drop(7, "S2");
  assert.deepEqual(frames.list(7), []);
  await frames.arm(7);
  frames.forget(7);
  assert.deepEqual(frames.list(7), []);
  fake.addTab({ id: 8 });
  fake.attached.add(8);
  fake.frameTargets.set(8, [frame("S3", null)]);
  await frames.arm(7);
  await frames.arm(8);
  assert.equal(frames.list(7).length + frames.list(8).length, 3);
  frames.clear();
  assert.deepEqual(frames.list(7), []);
  assert.deepEqual(frames.list(8), []);
});

test("a session that detaches or is dropped takes the sessions of the frames it holds with it, at any depth", async () => {
  fake.frameTargets.set(7, [frame("S1", null), frame("S2", "S1"), frame("S3", "S2"), frame("S4", null), frame("S5", "S4")]);
  await frames.arm(7);
  assert.equal(frames.list(7).length, 5);
  fake.onEvent.fire({ tabId: 7 }, "Target.detachedFromTarget", { sessionId: "S1" });
  assert.deepEqual(
    frames.list(7).map((s) => s.sessionId),
    ["S4", "S5"],
  );
  frames.drop(7, "S4");
  assert.deepEqual(frames.list(7), []);
});

test("events outside the allowlist are dropped without reading their params", () => {
  const seen: CdpEvent[] = [];
  onCdpEvent((_, event) => seen.push(event));
  const trap = new Proxy({}, {
    get() {
      throw new Error("params read");
    },
  }) as Record<string, unknown>;
  for (const method of ["DOM.childNodeInserted", "DOM.setChildNodes", "Runtime.consoleAPICalled", "Network.requestWillBeSent"]) {
    fake.onEvent.fire({ tabId: 7 }, method, trap);
  }
  fake.onEvent.fire({}, "Target.attachedToTarget", { sessionId: "X", targetInfo: { targetId: "T", type: "iframe", url: "" } });
  fake.onEvent.fire({ tabId: 7 }, "Target.attachedToTarget", { sessionId: 5 });
  assert.deepEqual(seen, []);
  assert.deepEqual(frames.list(7), []);
});

test("forget and clear also drop the arming still in progress, so the next arm does not wait for it", async () => {
  fake.addTab({ id: 8 });
  fake.attached.add(8);
  let release = (): void => undefined;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  fake.cdp.set("Target.setAutoAttach", async (call) => {
    if (call.sessionId !== undefined) {
      await gate;
    }
    return {};
  });
  const attach = (tabId: number, sessionId: string): void =>
    fake.onEvent.fire({ tabId }, "Target.attachedToTarget", {
      sessionId,
      targetInfo: { targetId: `T-${sessionId}`, type: "iframe", url: "https://example.com/" },
    });
  const armsAtOnce = async (tabId: number): Promise<boolean> => {
    const late = new Promise<false>((resolve) => setTimeout(() => resolve(false), 50));
    return Promise.race([frames.arm(tabId).then(() => true as const), late]);
  };
  attach(7, "S1");
  frames.forget(7);
  assert.equal(await armsAtOnce(7), true);
  attach(7, "S2");
  attach(8, "S3");
  frames.clear();
  assert.equal(await armsAtOnce(7), true);
  assert.equal(await armsAtOnce(8), true);
  release();
});
