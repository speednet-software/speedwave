import type { CanvasPort } from "./canvas.ts";
import { onFrameEvent } from "./debugger.ts";
import { FrameSessions } from "./frame-sessions.ts";
import type { KeyStore } from "./keystore.ts";
import { Link, type Clock } from "./link.ts";
import { openNativePort } from "./native.ts";
import { runOp } from "./ops.ts";
import type { Channel } from "./protocol.ts";
import {
  abandonSession,
  addTab,
  clearPendingTabs,
  closeSession,
  debuggerDetached,
  openSession,
  tabClosed,
  tabUpdated,
} from "./session.ts";
import { getLinkStatus, setLinkStatus } from "./state.ts";
import type { PanelRequest, PanelResponse } from "../shared/types.ts";

export interface ControllerDeps {
  channel: Channel;
  browser: { brand: string; major: number };
  keyStore: KeyStore;
  randomBytes(length: number): Uint8Array;
  generateKeyPair(): Promise<CryptoKeyPair>;
  canvas: CanvasPort;
  cdpTimeoutMs?: number;
  clock?: Clock;
}

export interface Controller {
  readonly link: Link | null;
  start(): Promise<void>;
  connect(): Link;
  handlePanelRequest(request: PanelRequest): Promise<PanelResponse>;
  tabRemoved(tabId: number): Promise<void>;
  tabUpdated(tabId: number, change: chrome.tabs.OnUpdatedInfo): Promise<void>;
  debuggerDetached(tabId: number): Promise<void>;
}

export function isPanelRequest(value: unknown): value is PanelRequest {
  if (typeof value !== "object" || value === null) {
    return false;
  }
  const cmd = (value as { cmd?: unknown }).cmd;
  if (cmd === "add_tab") {
    return Number.isSafeInteger((value as { tabId?: unknown }).tabId);
  }
  return cmd === "connect" || cmd === "pair";
}

export function isFromPanel(sender: chrome.runtime.MessageSender): boolean {
  if (sender.id !== chrome.runtime.id || sender.url === undefined) {
    return false;
  }
  let url: URL;
  try {
    url = new URL(sender.url);
  } catch {
    return false;
  }
  url.search = "";
  url.hash = "";
  return url.href === chrome.runtime.getURL("panel.html");
}

const timerClock: Clock = {
  setTimeout: (run, ms) => setTimeout(run, ms),
  clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

export function createController(deps: ControllerDeps): Controller {
  let link: Link | null = null;
  const frames = new FrameSessions(deps.cdpTimeoutMs);
  onFrameEvent((tabId, event) => frames.handle(tabId, event));

  const connect = (): Link => {
    if (link !== null && !link.isClosed) {
      return link;
    }
    const current: Link = new Link(openNativePort(), {
      channel: deps.channel,
      extVersion: chrome.runtime.getManifest().version,
      extensionOrigin: chrome.runtime.getURL(""),
      browser: deps.browser,
      keyStore: deps.keyStore,
      randomBytes: deps.randomBytes,
      generateKeyPair: deps.generateKeyPair,
      clock: deps.clock ?? timerClock,
      handlers: {
        onSessionOpen: async (id, body) => {
          try {
            await openSession(id, body, current);
          } catch {
            await setLinkStatus({ ...(await getLinkStatus()), error: "TAB_UNAVAILABLE" });
          }
        },
        onSessionClose: async (id) => {
          await closeSession(id);
          frames.clear();
        },
        onOpCall: (session, body) => runOp(session, body, { frames, canvas: deps.canvas, timeoutMs: deps.cdpTimeoutMs }),
        onDesktopError: () => clearPendingTabs(),
        onClosed: async () => {
          await abandonSession();
          frames.clear();
        },
      },
    });
    link = current;
    void current.start();
    return current;
  };

  return {
    get link() {
      return link;
    },
    async start() {
      await abandonSession();
      await setLinkStatus({ state: "disconnected", code: null, error: null });
      connect();
    },
    connect,
    async handlePanelRequest(request) {
      switch (request.cmd) {
        case "connect":
          connect();
          return { ok: true, detail: "connecting" };
        case "pair":
          connect().requestPairing();
          return { ok: true, detail: "pairing" };
        case "add_tab":
          return { ok: true, detail: await addTab(request.tabId, link) };
      }
    },
    tabRemoved: async (tabId) => {
      frames.forget(tabId);
      await tabClosed(tabId, link);
    },
    tabUpdated: (tabId, change) => tabUpdated(tabId, change, link),
    debuggerDetached: async (tabId) => {
      frames.forget(tabId);
      await debuggerDetached(tabId, link);
    },
  };
}
