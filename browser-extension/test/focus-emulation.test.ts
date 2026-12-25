import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { emulateFocus } from "../src/sw/focus-emulation.ts";
import { installFakeChrome, type FakeChrome } from "./support/fake-chrome.ts";

let fake: FakeChrome;

beforeEach(() => {
  fake = installFakeChrome();
  for (const id of [7, 8]) {
    fake.addTab({ id });
    fake.attached.add(id);
  }
  fake.session.data.set("session", { id: "s1", level: "act", sites: { mode: "list", rules: [] }, tabs: [], screenshotSites: [] });
  fake.cdp.set("Emulation.setFocusEmulationEnabled", () => ({}));
});

function emulation(): string[] {
  return fake.cdpCalls.filter((c) => c.method === "Emulation.setFocusEmulationEnabled").map((c) => `${c.tabId} ${String(c.params["enabled"])}`);
}

test("focus emulation is on while one holder holds it and off after it lets go", async () => {
  const release = await emulateFocus(7, undefined);
  assert.deepEqual(emulation(), ["7 true"]);
  await release();
  assert.deepEqual(emulation(), ["7 true", "7 false"]);
});

test("a holder that lets go while another still holds focus emulation leaves it on until the last one lets go", async () => {
  const action = await emulateFocus(7, undefined);
  const screenshot = await emulateFocus(7, undefined);
  await screenshot();
  assert.deepEqual(emulation(), ["7 true", "7 true"]);
  await action();
  assert.deepEqual(emulation(), ["7 true", "7 true", "7 false"]);
});

test("holders of different tabs do not keep each other's focus emulation on", async () => {
  const first = await emulateFocus(7, undefined);
  const second = await emulateFocus(8, undefined);
  await first();
  assert.deepEqual(emulation(), ["7 true", "8 true", "7 false"]);
  await second();
  assert.deepEqual(emulation(), ["7 true", "8 true", "7 false", "8 false"]);
});

test("a holder whose enabling fails does not count, so the next holder turns focus emulation off when it lets go", async () => {
  fake.cdpErrors.set("7:Emulation.setFocusEmulationEnabled", { code: -32000, message: "gone" });
  await assert.rejects(emulateFocus(7, undefined));
  fake.cdpErrors.delete("7:Emulation.setFocusEmulationEnabled");
  const release = await emulateFocus(7, undefined);
  await release();
  assert.deepEqual(emulation().slice(-2), ["7 true", "7 false"]);
});

test("letting go twice does not end another holder's focus emulation", async () => {
  const action = await emulateFocus(7, undefined);
  const screenshot = await emulateFocus(7, undefined);
  await screenshot();
  await screenshot();
  assert.ok(!emulation().includes("7 false"));
  await action();
  assert.deepEqual(emulation().filter((c) => c === "7 false"), ["7 false"]);
});

test("letting go waits at most a second for a page that does not answer, and the next holder turns it on again", async () => {
  const release = await emulateFocus(7, undefined);
  fake.cdp.set("Emulation.setFocusEmulationEnabled", (call) => (call.params["enabled"] === false ? new Promise(() => undefined) : {}));
  const started = Date.now();
  await release();
  const waited = Date.now() - started;
  assert.ok(waited >= 900 && waited < 2_000, `${waited} ms`);
  fake.cdp.set("Emulation.setFocusEmulationEnabled", () => ({}));
  await emulateFocus(7, undefined);
  assert.deepEqual(emulation(), ["7 true", "7 false", "7 true"]);
});
