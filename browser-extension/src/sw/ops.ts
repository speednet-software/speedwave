import { invalidateTab } from "./act.ts";
import { addHistory } from "./act-panel.ts";
import { closeTab, navigate, openTab, scroll, type BrowseContext } from "./browse.ts";
import type { CanvasPort } from "./canvas.ts";
import { BROWSE_OP_DEADLINE_MS, Deadline } from "./deadline.ts";
import { CdpTimeout, sendCommand, SNAPSHOT_PARAMS } from "./debugger.ts";
import { closeDownloadWindow, openDownloadWindow } from "./downloads.ts";
import type { FrameSessions } from "./frame-sessions.ts";
import type { NavigationEnv } from "./navigation.ts";
import { failure, type Bodies, type ErrorCode, type Op, type OpResult, type TabInfo } from "./protocol.ts";
import { protectedPage } from "./pages.ts";
import { readPage } from "./read-page.ts";
import { forgetFrame, heldFrame, measureView, onSite, placeOnView, type PlacedPoint, type ScreenFrame } from "./screen-frame.ts";
import { screenshot } from "./screenshot.ts";
import { offerScreenshots } from "./screenshot-offer.ts";
import { confirmRead, currentRefusal, describeTab, recordPasswords, recordRead, refusal, serialized, type SessionEnv } from "./session.ts";
import { getSession } from "./state.ts";
import { framesAllowedBy, screenshotSites } from "./verdict.ts";
import { opDescription } from "../shared/descriptions.ts";
import type { SessionState, SessionTab } from "../shared/types.ts";

export interface OpContext {
  frames: FrameSessions;
  canvas: CanvasPort;
  timeoutMs: number | undefined;
  navigation: NavigationEnv;
}

interface TabCall {
  session: SessionState;
  tab: SessionTab;
  body: Bodies["op.call"];
  env: SessionEnv;
  context: OpContext;
  frame: ScreenFrame | null;
}

type TabOp = Exclude<Op, "list_tabs">;

type BrowseHandler = (call: TabCall, browse: BrowseContext) => Promise<OpResult>;

type TabHandler =
  | { browse: false; run: (call: TabCall) => Promise<OpResult> }
  | { browse: true; readsPage: (body: Bodies["op.call"]) => boolean; run: BrowseHandler };

const HOLD_REFUSALS: readonly ErrorCode[] = ["CONSENT_PENDING", "CONSENT_DENIED"];

const TAB_OPS: Record<TabOp, TabHandler> = {
  read_page: { browse: false, run: readTab },
  screenshot: { browse: false, run: readTab },
  navigate: {
    browse: true,
    readsPage: (body) => body.link !== null,
    run: ({ session, tab, body }, browse) => navigate(session.id, tab, body, browse),
  },
  open_tab: { browse: true, readsPage: () => true, run: ({ session, tab, body }, browse) => openTab(session.id, tab, body, browse) },
  close_tab: { browse: true, readsPage: () => false, run: ({ tab }) => closeTab(tab) },
  scroll: { browse: true, readsPage: () => true, run: scrollAt },
};

export async function runOp(
  sessionId: string | null,
  body: Bodies["op.call"],
  env: SessionEnv,
  context: OpContext,
): Promise<OpResult> {
  const session = await serialized(getSession);
  if (session === null || sessionId === null || session.id !== sessionId) {
    return failure("NO_SESSION");
  }
  const result = await sessionOp(session, body, env, context);
  const origin = body.op === "list_tabs" ? "" : (session.tabs.find((t) => t.ref === body.tab)?.origin ?? "");
  await addHistory({ session: session.id, text: opDescription(body), outcome: result.error ?? "done", origin, at: context.navigation.now() });
  return result;
}

async function sessionOp(session: SessionState, body: Bodies["op.call"], env: SessionEnv, context: OpContext): Promise<OpResult> {
  const refused = refusal(session, body.op === "list_tabs" ? null : body.tab);
  if (refused !== null) {
    return failure(refused);
  }
  if (body.op === "list_tabs") {
    return listTabs(session, context.timeoutMs);
  }
  const handler = TAB_OPS[body.op];
  if (handler.browse && session.level === "view") {
    return failure("BROWSE_DISABLED");
  }
  const tab = session.tabs.find((t) => t.ref === body.tab);
  if (tab === undefined) {
    return failure("TAB_NOT_IN_SESSION");
  }
  const call: TabCall = { session, tab, body, env, context, frame: heldFrame(session.id, tab.ref) };
  return handler.browse ? runBrowseOp(call, handler.readsPage(body), handler.run) : handler.run(call);
}

async function listTabs(session: SessionState, timeoutMs: number | undefined): Promise<OpResult> {
  const tabs: TabInfo[] = await Promise.all(
    session.tabs.map(async (tab) => {
      const live = tab.heldOrigin === null ? await describeTab(tab.tabId, timeoutMs).catch(() => null) : null;
      if (live === null || live.origin === null) {
        return { tab: tab.ref, title: tab.title, origin: tab.origin };
      }
      return { tab: tab.ref, title: live.title, origin: live.origin };
    }),
  );
  return { result: { tabs }, error: null };
}

async function runBrowseOp(call: TabCall, readsPage: boolean, run: BrowseHandler): Promise<OpResult> {
  const { navigation } = call.context;
  invalidateTab(call.session.id, call.tab.ref);
  forgetFrame(call.session.id, call.tab.ref);
  await openDownloadWindow(navigation.now());
  try {
    const deadline = new Deadline(BROWSE_OP_DEADLINE_MS);
    const refused = await confirmLive(call, deadline.left(), readsPage);
    if (refused !== null && (readsPage || !HOLD_REFUSALS.includes(refused))) {
      return failure(refused);
    }
    return await run(call, { env: call.env, navigation, deadline });
  } finally {
    await closeDownloadWindow(navigation.now());
  }
}

async function scrollAt(call: TabCall, browse: BrowseContext): Promise<OpResult> {
  const at = await wheelPoint(call, browse.deadline);
  return typeof at === "string" ? failure(at) : scroll(call.session.id, call.tab, call.body, browse, at);
}

async function wheelPoint({ session, tab, body, frame }: TabCall, deadline: Deadline): Promise<PlacedPoint | ErrorCode | null> {
  if (body.coordinate === undefined) {
    return null;
  }
  const sites = screenshotSites(session);
  if (sites.length === 0) {
    return "ACTION_BLOCKED_BY_POLICY";
  }
  if (frame === null) {
    return "SCREENSHOT_OUTDATED";
  }
  let placed: PlacedPoint | ErrorCode;
  try {
    const target = { tabId: tab.tabId };
    const view = await measureView(target, await sendCommand(target, "DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS, deadline.left()), deadline.left());
    placed = placeOnView(frame, view, body.coordinate) ?? "SCREENSHOT_OUTDATED";
  } catch (error) {
    placed = error instanceof CdpTimeout ? "TIMEOUT" : "TAB_UNAVAILABLE";
  }
  const shown = typeof placed === "string" || onSite(placed, sites);
  return shown ? placed : "NOT_ACTIONABLE";
}

async function readTab(call: TabCall): Promise<OpResult> {
  const { session, tab, body, env, context } = call;
  const confirmed = await confirmLive(call, context.timeoutMs, true);
  if (confirmed !== null) {
    return failure(confirmed);
  }
  if (session.level === "act" && session.sensitivePages === null) {
    return failure("SESSION_BUSY");
  }
  const sensitivePages = session.sensitivePages ?? [];
  const isProtected = (url: string): boolean => protectedPage(url, sensitivePages) !== null;
  const page =
    body.op === "screenshot"
      ? {
          ...(await screenshot(
            { session: session.id, tab, region: body.region ?? null, revealed: screenshotSites(session) },
            { canvas: context.canvas, frames: context.frames, allowsFrame: framesAllowedBy(session), isProtected, timeoutMs: context.timeoutMs },
          )),
          page: null,
        }
      : {
          ...(await readPage(tab, body.cursor, context.frames, framesAllowedBy(session), isProtected, context.timeoutMs, session.level === "act")),
          canvasSites: [],
          passwords: [],
        };
  const read = page.read;
  if (read.error !== null) {
    return failure((await currentRefusal(session.id, tab.ref)) ?? read.error);
  }
  if (read.result === null || !("origin" in read.result)) {
    return read;
  }
  const refused = await confirmRead(session.id, tab.ref, read.result.origin, env, true);
  if (refused !== null) {
    return failure(refused);
  }
  if (page.page !== null) {
    await recordRead(session.id, tab.ref, page.page);
  }
  if (page.passwords.length > 0) {
    await recordPasswords(session.id, tab.ref, page.passwords);
  }
  await offerScreenshots(session, tab, page.canvasSites, env);
  return read;
}

async function confirmLive({ session, tab, env }: TabCall, timeoutMs: number | undefined, prompt: boolean): Promise<ErrorCode | null> {
  if (!tab.originUnconfirmed && tab.heldOrigin === null) {
    return null;
  }
  const live = await describeTab(tab.tabId, timeoutMs).catch(() => null);
  if (live === null) {
    return "TAB_UNAVAILABLE";
  }
  return confirmRead(session.id, tab.ref, live.origin, env, prompt);
}
