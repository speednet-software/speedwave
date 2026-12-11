import { createController, isFromPanel, isPanelRequest } from "./controller.ts";
import { generateEcdhKeyPair, randomBytes } from "./crypto.ts";
import { onTabDetached } from "./debugger.ts";
import { indexedDbKeyStore } from "./keystore.ts";
import { BROWSER_BRAND_PATTERN, type Channel } from "./protocol.ts";
import type { PanelResponse } from "../shared/types.ts";

declare const __SPEEDWAVE_CHANNEL__: Channel;

const RECONNECT_ALARM = "speedwave-reconnect";

interface UserAgentBrand {
  brand: string;
  version: string;
}

function browserInfo(): { brand: string; major: number } {
  const data = (navigator as Navigator & { userAgentData?: { brands?: UserAgentBrand[] } }).userAgentData;
  const brands = (data?.brands ?? []).filter((b) => !/not.?a.?brand/i.test(b.brand));
  const chosen = brands.find((b) => b.brand !== "Chromium") ?? brands[0];
  if (chosen === undefined || !BROWSER_BRAND_PATTERN.test(chosen.brand)) {
    return { brand: "unknown", major: 0 };
  }
  const major = Number.parseInt(chosen.version, 10);
  return { brand: chosen.brand, major: Number.isSafeInteger(major) && major >= 0 && major <= 0xffffffff ? major : 0 };
}

const controller = createController({
  channel: __SPEEDWAVE_CHANNEL__,
  browser: browserInfo(),
  keyStore: indexedDbKeyStore,
  randomBytes,
  generateKeyPair: generateEcdhKeyPair,
});

async function startWorker(): Promise<void> {
  await chrome.sidePanel
    .setPanelBehavior({ openPanelOnActionClick: true })
    .catch((error: unknown) => console.error("setPanelBehavior failed", error));
  if ((await chrome.alarms.get(RECONNECT_ALARM)) === undefined) {
    await chrome.alarms.create(RECONNECT_ALARM, { periodInMinutes: 1 });
  }
  await controller.start();
}

const started = startWorker();

chrome.runtime.onMessage.addListener((message: unknown, sender, sendResponse: (response: PanelResponse) => void) => {
  if (!isFromPanel(sender) || !isPanelRequest(message)) {
    return false;
  }
  started
    .then(() => controller.handlePanelRequest(message))
    .then(sendResponse, (error: unknown) =>
      sendResponse({ ok: false, error: error instanceof Error ? error.message : "failed" }),
    );
  return true;
});

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === RECONNECT_ALARM) {
    void started.then(() => controller.connect());
  }
});

chrome.tabs.onRemoved.addListener((tabId) => {
  void controller.tabRemoved(tabId);
});

chrome.tabs.onCreated.addListener((tab) => {
  if (tab.id !== undefined) {
    void controller.tabCreated(tab.id, tab.openerTabId);
  }
});

chrome.tabs.onUpdated.addListener((tabId, change) => {
  void controller.tabUpdated(tabId, change);
});

chrome.tabGroups.onRemoved.addListener((group) => {
  void controller.groupRemoved(group.id);
});

onTabDetached((tabId, reason) => {
  void controller.debuggerDetached(tabId, reason);
});
