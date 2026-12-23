import {
  answerConsent,
  cancelAction,
  commitAction,
  forgetActions,
  prepareAction,
  requestConsent,
  tabNavigated,
  type ActContext,
} from "./act.ts";
import { resetActPanel } from "./act-panel.ts";
import { showSession, trackOp } from "./badge.ts";
import type { CanvasPort } from "./canvas.ts";
import { askAboutSite, decideConsent } from "./consent.ts";
import { onCdpEvent } from "./debugger.ts";
import { determineFilename, downloadAnnounced, type DownloadCandidate } from "./downloads.ts";
import { FrameSessions } from "./frame-sessions.ts";
import type { KeyStore } from "./keystore.ts";
import { Link, type Clock } from "./link.ts";
import { openNativePort } from "./native.ts";
import { mainFrameLoaded, mainFrameNavigated, requestPaused, type NavigationEnv } from "./navigation.ts";
import { runOp } from "./ops.ts";
import { PageWatch } from "./page-watch.ts";
import { CONSENT_ANSWERS, isOrigin, type Channel, type ConsentAnswer, type ErrorCode } from "./protocol.ts";
import { forgetFrames } from "./screen-frame.ts";
import { answerOffer } from "./screenshot-offer.ts";
import {
  abandonSession,
  addTab,
  clearPendingTabs,
  closeSession,
  debuggerDetached,
  endSession,
  groupRemoved,
  openSession,
  releaseTab,
  resumeSession,
  stopFromDesktop,
  stopSession,
  tabClosed,
  tabCreated,
  tabUpdated,
  updatePages,
  updatePolicy,
  type SessionEnv,
} from "./session.ts";
import {
  forgetActiveProject,
  forgetConfirmedOrigins,
  getLinkStatus,
  getReconnectFailures,
  setActiveProject,
  setLinkStatus,
  setReconnectFailures,
} from "./state.ts";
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
  now?: () => number;
}

export interface Controller {
  readonly link: Link | null;
  start(): Promise<void>;
  connect(source?: ConnectSource): Promise<Link>;
  handlePanelRequest(request: PanelRequest): Promise<PanelResponse>;
  tabRemoved(tabId: number): Promise<void>;
  tabCreated(tabId: number, openerTabId: number | undefined): Promise<void>;
  tabUpdated(tabId: number, change: chrome.tabs.OnUpdatedInfo): Promise<void>;
  groupRemoved(groupId: number): Promise<void>;
  debuggerDetached(tabId: number, reason: string): Promise<void>;
  determiningFilename(item: DownloadCandidate, suggest: () => void): boolean;
}

export const RECONNECT_ALARM = "speedwave-reconnect";
const RECONNECT_PERIOD_MINUTES = 1;
const RECONNECT_SLOW_PERIOD_MINUTES = 5;
const RECONNECT_SLOW_AFTER_FAILURES = 10;
const timerClock: Clock = {
  setTimeout: (run, ms) => setTimeout(run, ms),
  clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

type ConnectSource = "person" | "panel_open" | "alarm" | "worker_start";

export function createController(deps: ControllerDeps): Controller {
  let link: Link | null = null;
  const clock = deps.clock ?? timerClock;
  const frames = new FrameSessions(deps.cdpTimeoutMs);
  const navigation: NavigationEnv = { clock, now: deps.now ?? Date.now };
  const watch = new PageWatch();
  onCdpEvent((tabId, event) => {
    if (event.kind === "paused") {
      void requestPaused(tabId, event, navigation);
    } else if (event.kind === "main_frame_navigated") {
      mainFrameNavigated(tabId);
      watch.navigated(tabId);
      void tabNavigated(tabId);
    } else if (event.kind === "main_frame_loaded") {
      mainFrameLoaded(tabId);
    } else if (event.kind === "dialog_opened") {
      watch.dialogOpened(tabId, { sessionId: event.sessionId, type: event.type, message: event.message });
    } else if (event.kind === "dialog_closed") {
      watch.dialogClosed(tabId);
    } else if (event.kind === "download") {
      downloadAnnounced(tabId, event.url, navigation.now());
    } else {
      frames.handle(tabId, event);
    }
  });
  const context = { frames, canvas: deps.canvas, timeoutMs: deps.cdpTimeoutMs, navigation };
  const env: SessionEnv = {
    get link() {
      return link;
    },
    clock,
    halted: (sessionId) => forgetActions((id) => id !== sessionId),
  };
  const act: ActContext = {
    frames,
    navigation,
    watch,
    env,
    canvas: deps.canvas,
    timeoutMs: deps.cdpTimeoutMs,
    answer: async (session, body) => {
      if (link === null || !link.isReady) {
        throw new Error("Not connected to Speedwave Desktop.");
      }
      await link.sendConsentAnswer(session, body);
    },
  };

  let opening: Promise<Link> | null = null;

  const connect = async (source: ConnectSource = "person"): Promise<Link> => {
    for (;;) {
      const previous = link;
      if (previous !== null && !previous.isClosed) {
        return previous;
      }
      if (opening !== null) {
        return opening;
      }
      if (previous === null) {
        break;
      }
      await previous.whenClosed();
      if (link === previous && opening === null) {
        break;
      }
    }
    opening = open(source);
    try {
      return await opening;
    } finally {
      opening = null;
    }
  };

  const open = async (source: ConnectSource): Promise<Link> => {
    const keptError = source === "person" ? null : (await getLinkStatus()).error;
    const current: Link = new Link(openNativePort(), {
      channel: deps.channel,
      extVersion: chrome.runtime.getManifest().version,
      extensionOrigin: chrome.runtime.getURL(""),
      browser: deps.browser,
      keyStore: deps.keyStore,
      randomBytes: deps.randomBytes,
      generateKeyPair: deps.generateKeyPair,
      clock,
      now: navigation.now,
      keptError,
      handlers: {
        onProjectActive: (label) => setActiveProject(label),
        onSessionOpen: async (id, body) => {
          const failure = await openSession(id, body, env).catch((): ErrorCode => "TAB_UNAVAILABLE");
          await setLinkStatus({ ...(await getLinkStatus()), error: failure });
        },
        onSessionPolicy: async (id, body) => {
          await updatePolicy(id, body, env);
          if (body.level !== "act") {
            forgetActions();
          }
        },
        onSessionPages: (id, body) => updatePages(id, body),
        onSessionStop: (id) => stopFromDesktop(id, env),
        onSiteRequest: (id, body) => askAboutSite(id, body.origin),
        onSessionClose: async (id) => {
          await closeSession(id);
          frames.clear();
          forgetActions();
          forgetFrames();
        },
        onOpCall: (session, body) => trackOp(() => runOp(session, body, env, context)),
        onOpPrepare: (session, body) => trackOp(() => prepareAction(session, body, act)),
        onOpCommit: (session, body) => commitAction(session, body, act),
        onOpCancel: (session, body) => cancelAction(session, body),
        onConsentRequest: (session, body) => requestConsent(session, body, act),
        onDesktopError: () => clearPendingTabs(),
        onClosed: async () => {
          await forgetActiveProject();
          await abandonSession();
          frames.clear();
          forgetActions();
          forgetFrames();
          await scheduleReconnect(current);
        },
      },
    });
    link = current;
    void current.start();
    return current;
  };

  const scheduleReconnect = async (closed: Link): Promise<void> => {
    if ((await getLinkStatus()).state === "host_missing") {
      await chrome.alarms.clear(RECONNECT_ALARM);
      return;
    }
    const failures = closed.reachedReady ? 0 : (await getReconnectFailures()) + 1;
    await setReconnectFailures(failures);
    const period =
      failures >= RECONNECT_SLOW_AFTER_FAILURES ? RECONNECT_SLOW_PERIOD_MINUTES : RECONNECT_PERIOD_MINUTES;
    if ((await chrome.alarms.get(RECONNECT_ALARM))?.periodInMinutes !== period) {
      await chrome.alarms.create(RECONNECT_ALARM, { delayInMinutes: period, periodInMinutes: period });
    }
  };

  return {
    get link() {
      return link;
    },
    async start() {
      await forgetConfirmedOrigins();
      await forgetActiveProject();
      await abandonSession();
      await resetActPanel();
      await showSession(null);
      await setLinkStatus({ state: "disconnected", code: null, expiresAt: null, error: (await getLinkStatus()).error });
      await connect("worker_start");
    },
    connect,
    async handlePanelRequest(request) {
      switch (request.cmd) {
        case "open":
          await connect("panel_open");
          return { ok: true, detail: "connecting" };
        case "connect":
          await connect("person");
          return { ok: true, detail: "connecting" };
        case "pair":
          (await connect("person")).requestPairing();
          return { ok: true, detail: "pairing" };
        case "cancel_pairing":
          return { ok: true, detail: (await link?.cancelPairing()) === true ? "cancelled" : "nothing to cancel" };
        case "add_tab":
          return { ok: true, detail: await addTab(request.tabId, request.projectLabel, env) };
        case "remove_tab":
          await releaseTab(request.tabId, env);
          return { ok: true, detail: "removed" };
        case "stop":
          await stopSession(env);
          frames.clear();
          return { ok: true, detail: "stopped" };
        case "resume":
          await resumeSession(env);
          return { ok: true, detail: "resumed" };
        case "end":
          await endSession(env);
          frames.clear();
          forgetActions();
          forgetFrames();
          return { ok: true, detail: "ended" };
        case "consent":
          await decideConsent(request.origin, request.address, request.allow, env, navigation.now());
          return { ok: true, detail: request.allow ? "allowed" : "denied" };
        case "answer":
          await answerConsent(request.consentId, request.digest, request.answer, act);
          return { ok: true, detail: request.answer };
        case "screenshots":
          await answerOffer(request.origin, request.setUp, env);
          return { ok: true, detail: request.setUp ? "sent" : "dismissed" };
      }
    },
    tabRemoved: async (tabId) => {
      frames.forget(tabId);
      watch.forget(tabId);
      await tabClosed(tabId, env);
    },
    tabCreated: (tabId, openerTabId) => {
      if (openerTabId !== undefined) {
        watch.tabOpened(openerTabId);
      }
      return tabCreated(tabId, openerTabId);
    },
    tabUpdated: (tabId, change) => tabUpdated(tabId, change, env),
    groupRemoved: (groupId) => groupRemoved(groupId, env),
    debuggerDetached: async (tabId, reason) => {
      frames.forget(tabId);
      await debuggerDetached(tabId, reason, env);
    },
    determiningFilename: (item, suggest) => determineFilename(item, suggest, env, navigation.now),
  };
}

export function isPanelRequest(value: unknown): value is PanelRequest {
  if (typeof value !== "object" || value === null) {
    return false;
  }
  const cmd = (value as { cmd?: unknown }).cmd;
  if (cmd === "remove_tab") {
    return Number.isSafeInteger((value as { tabId?: unknown }).tabId);
  }
  if (cmd === "add_tab") {
    const { tabId, projectLabel } = value as { tabId?: unknown; projectLabel?: unknown };
    return Number.isSafeInteger(tabId) && (projectLabel === undefined || typeof projectLabel === "string");
  }
  if (cmd === "consent") {
    const { origin, address, allow } = value as { origin?: unknown; address?: unknown; allow?: unknown };
    return typeof origin === "string" && isOrigin(origin) && (address === null || typeof address === "string") && typeof allow === "boolean";
  }
  if (cmd === "screenshots") {
    const { origin, setUp } = value as { origin?: unknown; setUp?: unknown };
    return typeof origin === "string" && isOrigin(origin) && typeof setUp === "boolean";
  }
  if (cmd === "answer") {
    const { consentId, digest, answer } = value as { consentId?: unknown; digest?: unknown; answer?: unknown };
    return typeof consentId === "string" && typeof digest === "string" && CONSENT_ANSWERS.includes(answer as ConsentAnswer);
  }
  return ["open", "connect", "pair", "cancel_pairing", "stop", "resume", "end"].includes(String(cmd));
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
