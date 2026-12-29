import { withConsent } from "./consent-queue.ts";
import { withPasswords } from "./elements.ts";
import { attachTab, blockedByExtension, CdpFailure, cdpErrorCode, CdpTimeout, detachTab, findBlocker, sendCommand } from "./debugger.ts";
import type { Clock } from "./link.ts";
import type { ReadMarks } from "./read-page.ts";
import { webOrigin } from "./origin.ts";
import { truncateTitle, type Bodies, type ErrorCode, type EventKind, type SessionCloseReason } from "./protocol.ts";
import { allows, denied } from "./sites.ts";
import {
  addLostSession,
  getActiveProject,
  getPendingTabs,
  getSession,
  setPendingTabs,
  setSession,
} from "./state.ts";
import { targetVerdict } from "./verdict.ts";
import type { PendingConsent, SessionState, SessionTab, StopCause } from "../shared/types.ts";

const GROUP_TITLE_PREFIX = "Speedwave: ";
const GROUP_COLOR = "blue";
const GROUP_CHECK_DELAY_MS = 500;
const REATTACH_CAP_MS = 30_000;
const REATTACH_DELAYS_MS = [1_000, 2_000, 4_000, 8_000, 16_000, REATTACH_CAP_MS] as const;

const MAX_TAB_LINKS = 10_000;
const ORIGIN_REREADS = 5;
const ORIGIN_REREAD_MS = 100;

const PROJECT_CHANGED = "The project changed. Check the project shown and add the tab again.";

interface SessionLink {
  readonly isReady: boolean;
  readonly announcesScreenshots: boolean;
  requestSession(projectLabel: string): Promise<void>;
  sendEvent(session: string, body: Bodies["event"]): Promise<void>;
  sendSessionClose(session: string, reason: SessionCloseReason): Promise<void>;
}

export interface SessionEnv {
  readonly link: SessionLink | null;
  readonly clock: Clock;
  halted(sessionId: string): void;
}

interface TargetSummary {
  origin: string | null;
  title: string;
}

type AddTabOutcome = "added" | "already_in_session" | "session_requested" | "queued_for_session";

type Leave = "removed" | "detached" | "offered" | "released";

type Reattach = "attached" | "left" | "blocked" | "failed";

class DeniedSite extends Error {
  constructor() {
    super("This site cannot be added to a session");
  }
}

let queue: Promise<unknown> = Promise.resolve();

const reattachRuns = new Map<number, symbol>();

export function addTab(tabId: number, shownProject: string | undefined, env: SessionEnv): Promise<AddTabOutcome> {
  return serialized(async () => {
    const tab = await chrome.tabs.get(tabId);
    if (tab.incognito) {
      throw new Error("Incognito tabs cannot be added");
    }
    const link = env.link;
    const session = await getSession();
    if (session === null) {
      if (link?.isReady !== true) {
        throw new Error("Speedwave Desktop is not connected");
      }
      const active = await getActiveProject();
      if (shownProject === undefined || active !== shownProject) {
        throw new Error(PROJECT_CHANGED);
      }
      const pending = await getPendingTabs();
      if (pending !== null) {
        if (!pending.includes(tabId)) {
          await setPendingTabs([...pending, tabId]);
        }
        return "queued_for_session";
      }
      await setPendingTabs([tabId]);
      try {
        await link.requestSession(shownProject);
      } catch (error) {
        await setPendingTabs(null);
        throw error;
      }
      return "session_requested";
    }
    if (shownProject !== undefined && shownProject !== session.projectLabel) {
      throw new Error(PROJECT_CHANGED);
    }
    if (session.tabs.some((t) => t.tabId === tabId)) {
      return "already_in_session";
    }
    if (session.halted) {
      throw new Error("The session is stopped. Resume it before you add tabs.");
    }
    await addToSession(session, tabId, env);
    return "added";
  });
}

export function openSession(id: string, body: Bodies["session.open"], env: SessionEnv): Promise<ErrorCode | null> {
  return serialized(async () => {
    const previous = await getSession();
    if (previous !== null) {
      await releaseTabs(previous);
    }
    const session: SessionState = {
      id,
      projectLabel: body.project_label,
      level: body.level,
      sites: body.sites,
      consent: body.consent,
      sensitivePages: null,
      showActions: true,
      screenshotSites: [],
      groupId: null,
      nextRef: 1,
      tabs: [],
      offered: [],
      halted: false,
      stoppedBy: null,
      denied: [],
      consents: [],
      allowedAddresses: [],
      downloadBlocked: false,
      unsettledSites: [],
      sitesNotAdded: [],
    };
    await setSession(session);
    const pending = (await getPendingTabs()) ?? [];
    await setPendingTabs(null);
    let failure: ErrorCode | null = null;
    for (const tabId of pending) {
      try {
        await addToSession(session, tabId, env);
      } catch (error) {
        failure ??= error instanceof DeniedSite ? "ORIGIN_DENIED_FIXED" : "TAB_UNAVAILABLE";
      }
    }
    if (pending.length > 0) {
      await endIfEmpty(session, env);
    }
    return failure;
  });
}

export function updatePages(id: string, body: Bodies["session.pages"]): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    if (session?.id !== id) {
      return;
    }
    session.sensitivePages = body.sensitive_pages;
    session.showActions = body.show_actions;
    session.screenshotSites = body.work_from_screenshots ?? [];
    await setSession(session);
  });
}

export function updatePolicy(id: string, body: Bodies["session.policy"], env: SessionEnv): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    if (session?.id !== id) {
      return;
    }
    const before = session.sites;
    session.level = body.level;
    session.sites = body.sites;
    session.consent = body.consent;
    settleSites(session);
    await setSession(session);
    const dropped = (origin: string | null): boolean => origin !== null && allows(before, origin) && !allows(session.sites, origin);
    for (const tab of session.tabs.filter((t) => dropped(t.origin) || dropped(t.heldOrigin))) {
      await offerBack(session, tab, tab.heldOrigin ?? tab.origin, env);
    }
  });
}

function settleSites(session: SessionState): void {
  const added = (origin: string): boolean => allows(session.sites, origin);
  const refused = session.unsettledSites.filter((o) => !added(o));
  session.sitesNotAdded = [...new Set([...session.sitesNotAdded, ...refused])].filter((o) => !added(o));
  session.unsettledSites = [];
}

export function closeSession(id: string | null): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    if (session !== null && (id === null || session.id === id)) {
      await releaseTabs(session);
      await setSession(null);
    }
  });
}

export function endSession(env: SessionEnv): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    if (session === null) {
      return;
    }
    await sendClose(env, session.id, "ended");
    await releaseTabs(session);
    await setSession(null);
  });
}

export function abandonSession(): Promise<void> {
  return serialized(async () => {
    await setPendingTabs(null);
    const session = await getSession();
    if (session !== null) {
      await releaseTabs(session);
      await setSession(null);
      await addLostSession(session.id);
    }
  });
}

export function clearPendingTabs(): Promise<void> {
  return serialized(() => setPendingTabs(null));
}

export function tabClosed(tabId: number, env: SessionEnv): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    if (session === null) {
      return;
    }
    if (dropOffered(session, tabId)) {
      await setSession(session);
    }
    const tab = session.tabs.find((t) => t.tabId === tabId);
    if (tab !== undefined) {
      await leave(session, tab, "removed", env);
    }
  });
}

export function releaseTab(tabId: number, env: SessionEnv): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    const tab = session?.tabs.find((t) => t.tabId === tabId);
    if (session === null || tab === undefined) {
      throw new Error("This tab is not in the session");
    }
    await leave(session, tab, "released", env);
  });
}

export function tabCreated(tabId: number, openerTabId: number | undefined): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    if (
      openerTabId === undefined ||
      session === null ||
      !session.tabs.some((t) => t.tabId === openerTabId) ||
      session.tabs.some((t) => t.tabId === tabId)
    ) {
      return;
    }
    await offer(session, tabId, null);
    await ungroup(tabId);
  });
}

export function groupRemoved(groupId: number, env: SessionEnv): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    if (session !== null && session.groupId === groupId) {
      checkGroupLater(
        env,
        session.id,
        session.tabs.map((t) => t.tabId),
      );
    }
  });
}

export function tabUpdated(tabId: number, change: chrome.tabs.OnUpdatedInfo, env: SessionEnv): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    if (session === null) {
      return;
    }
    const tab = session.tabs.find((t) => t.tabId === tabId);
    if (tab === undefined) {
      if (change.groupId !== undefined && change.groupId === session.groupId && session.offered.some((o) => o.tabId === tabId)) {
        await ungroup(tabId);
      }
      return;
    }
    if (change.groupId !== undefined && change.groupId !== session.groupId) {
      checkGroupLater(env, session.id, [tabId]);
      return;
    }
    if (change.status === "loading" || change.status === "complete") {
      if (change.status === "loading" && holdsPage(tab)) {
        forgetPage(tab);
        await setSession(session);
      }
      const summary = await describeTab(tabId).catch(() => null);
      if (summary === null) {
        tab.originUnconfirmed = true;
        await setSession(session);
        return;
      }
      await checkOrigin(session, tab, summary.origin, env, false);
    }
  });
}

export function stopSession(env: SessionEnv): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    if (session === null) {
      throw new Error("No session");
    }
    if (!session.halted) {
      await halt(session, env, "person");
    }
  });
}

export function stopFromDesktop(sessionId: string, env: SessionEnv): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    if (session?.id === sessionId && !session.halted) {
      await halt(session, env, "desktop");
    }
  });
}

export function resumeSession(env: SessionEnv): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    if (session === null) {
      throw new Error("No session");
    }
    if (!session.halted) {
      return;
    }
    const blocked: SessionTab[] = [];
    const failed: SessionTab[] = [];
    for (const tab of [...session.tabs]) {
      if ((await getSession())?.id !== session.id) {
        return;
      }
      const outcome = await reattach(session, tab, env);
      if (outcome === "blocked") {
        blocked.push(tab);
      } else if (outcome === "failed") {
        failed.push(tab);
      }
    }
    if ((await getSession())?.id !== session.id) {
      return;
    }
    session.halted = false;
    session.stoppedBy = null;
    await setSession(session);
    await notify(env, session.id, event("resume", null));
    for (const tab of blocked) {
      await pause(session, tab, env);
    }
    for (const tab of failed) {
      await leave(session, tab, (await liveTab(tab.tabId)) !== null ? "detached" : "removed", env);
    }
  });
}

export function debuggerDetached(tabId: number, reason: string, env: SessionEnv): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    const tab = session?.tabs.find((t) => t.tabId === tabId);
    if (session === null || tab === undefined || session.halted) {
      return;
    }
    if (reason === "canceled_by_user") {
      await halt(session, env, "chrome_bar");
      return;
    }
    const exists = (await liveTab(tabId)) !== null;
    if (reason === "target_closed" && exists) {
      if (!tab.paused) {
        await pause(session, tab, env);
      }
      return;
    }
    reattachRuns.delete(tabId);
    await leave(session, tab, exists ? "detached" : "removed", env);
  });
}

export function confirmRead(
  sessionId: string,
  ref: string,
  origin: string | null,
  env: SessionEnv,
  prompt: boolean,
): Promise<ErrorCode | null> {
  return serialized(async () => {
    const session = await getSession();
    if (session?.id !== sessionId) {
      return "NO_SESSION";
    }
    const refused = refusal(session, ref);
    if (refused !== null) {
      return refused;
    }
    const tab = session.tabs.find((t) => t.ref === ref);
    return tab === undefined ? "TAB_NOT_IN_SESSION" : checkOrigin(session, tab, origin, env, prompt);
  });
}

export function settleNavigation(sessionId: string, ref: string, origin: string): Promise<ErrorCode | null> {
  return serialized(async () => {
    const session = await getSession();
    if (session?.id !== sessionId) {
      return "NO_SESSION";
    }
    const refused = refusal(session, ref);
    const tab = session.tabs.find((t) => t.ref === ref);
    if (refused !== null || tab === undefined) {
      return refused ?? "TAB_NOT_IN_SESSION";
    }
    tab.origin = origin;
    forgetPage(tab);
    tab.originUnconfirmed = false;
    tab.heldOrigin = null;
    await setSession(session);
    return null;
  });
}

export function groupAgentTab(sessionId: string, tabId: number): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    if (session?.id !== sessionId) {
      throw new Error("The session ended");
    }
    session.groupId = await groupTab(session, tabId);
    await setSession(session);
  });
}

export function adoptAgentTab(sessionId: string, tabId: number, origin: string, title: string, env: SessionEnv): Promise<string | null> {
  return serialized(async () => {
    const session = await getSession();
    if (session?.id !== sessionId || session.halted) {
      return null;
    }
    const tab: SessionTab = {
      ref: `t${session.nextRef}`,
      tabId,
      origin,
      title,
      paused: false,
      blocker: null,
      originUnconfirmed: false,
      heldOrigin: null,
      openedByAgent: true,
      links: [],
      elements: [],
      nextElement: 1,
      passwordFields: [],
    };
    session.nextRef += 1;
    session.tabs.push(tab);
    await setSession(session);
    await notify(env, session.id, event("tab.added", tab.ref, { origin, title }));
    return tab.ref;
  });
}

export function recordRead(sessionId: string, ref: string, marks: ReadMarks): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    const tab = session?.tabs.find((t) => t.ref === ref);
    if (session?.id === sessionId && tab !== undefined) {
      tab.links = marks.links.slice(0, MAX_TAB_LINKS);
      tab.elements = marks.elements;
      tab.nextElement = marks.nextElement;
      tab.passwordFields = withPasswords(tab.passwordFields, marks.passwords);
      await setSession(session);
    }
  });
}

export function recordPasswords(sessionId: string, ref: string, passwords: readonly string[]): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    const tab = session?.tabs.find((t) => t.ref === ref);
    if (session?.id === sessionId && tab !== undefined && passwords.some((p) => !tab.passwordFields.includes(p))) {
      tab.passwordFields = withPasswords(tab.passwordFields, passwords);
      await setSession(session);
    }
  });
}

export async function currentRefusal(sessionId: string, ref: string | null): Promise<ErrorCode | null> {
  const session = await serialized(getSession);
  return session?.id === sessionId ? refusal(session, ref) : null;
}

export async function actionFailure(sessionId: string, tab: SessionTab, error: unknown): Promise<ErrorCode> {
  const code = await failureCode(sessionId, tab, error);
  const method = error instanceof CdpFailure ? error.method : "none";
  console.warn(`browser action failed method=${method} code=${code} cdp=${cdpErrorCode(error) ?? "none"}`);
  return code;
}

async function failureCode(sessionId: string, tab: SessionTab, error: unknown): Promise<ErrorCode> {
  const refused = await currentRefusal(sessionId, tab.ref);
  if (refused !== null) {
    return refused;
  }
  if (error instanceof CdpTimeout) {
    return "TIMEOUT";
  }
  if ((await liveTab(tab.tabId)) === null) {
    return "TAB_UNAVAILABLE";
  }
  const session = await serialized(getSession);
  return session?.id === sessionId && session.tabs.some((t) => t.ref === tab.ref) ? "ACTION_FAILED" : "DEBUGGER_DETACHED";
}

export function refusal(session: SessionState, ref: string | null): ErrorCode | null {
  if (session.halted) {
    return "STOPPED_BY_USER";
  }
  return session.tabs.some((t) => t.ref === ref && t.paused) ? "BLOCKED_BY_OTHER_EXTENSION" : null;
}

export function serialized<T>(run: () => Promise<T>): Promise<T> {
  const result = queue.then(run);
  queue = result.catch(() => undefined);
  return result;
}

export async function describeTab(tabId: number, timeoutMs?: number): Promise<TargetSummary> {
  const response = (await sendCommand({ tabId }, "Target.getTargetInfo", {}, timeoutMs)) as {
    targetInfo?: { url?: unknown; title?: unknown };
  };
  const url = typeof response.targetInfo?.url === "string" ? response.targetInfo.url : "";
  const title = typeof response.targetInfo?.title === "string" ? response.targetInfo.title : "";
  return { origin: webOrigin(url), title: truncateTitle(title) };
}

async function addToSession(session: SessionState, tabId: number, env: SessionEnv): Promise<SessionTab> {
  session.groupId = await groupTab(session, tabId);
  await setSession(session);
  const summary = await attachTab(tabId)
    .then(() => describeTab(tabId))
    .catch((error: unknown) => refuseTab(tabId, error));
  if (summary.origin === null) {
    return refuseTab(tabId, new Error("Only web pages can be added"));
  }
  if (denied(summary.origin)) {
    return refuseTab(tabId, new DeniedSite());
  }
  const tab: SessionTab = {
    ref: `t${session.nextRef}`,
    tabId,
    origin: summary.origin,
    title: summary.title,
    paused: false,
    blocker: null,
    originUnconfirmed: false,
    heldOrigin: null,
    openedByAgent: false,
    links: [],
    elements: [],
    nextElement: 1,
    passwordFields: [],
  };
  session.nextRef += 1;
  session.tabs.push(tab);
  dropOffered(session, tabId);
  await setSession(session);
  await notify(env, session.id, event("tab.added", tab.ref, { origin: tab.origin, title: tab.title }));
  return tab;
}

async function groupTab(session: SessionState, tabId: number): Promise<number> {
  if (session.groupId !== null) {
    try {
      return await chrome.tabs.group({ groupId: session.groupId, tabIds: [tabId] });
    } catch {
      session.groupId = null;
    }
  }
  const groupId = await chrome.tabs.group({ tabIds: [tabId] });
  await chrome.tabGroups.update(groupId, { title: `${GROUP_TITLE_PREFIX}${session.projectLabel}`, color: GROUP_COLOR });
  return groupId;
}

async function refuseTab(tabId: number, error: unknown): Promise<never> {
  await detachTab(tabId);
  await ungroup(tabId);
  throw error;
}

async function releaseTabs(session: SessionState): Promise<void> {
  for (const tab of session.tabs) {
    await detachTab(tab.tabId);
    await ungroup(tab.tabId);
  }
}

function checkGroupLater(env: SessionEnv, sessionId: string, tabIds: number[]): void {
  env.clock.setTimeout(() => {
    void serialized(() => checkGroup(env, sessionId, tabIds));
  }, GROUP_CHECK_DELAY_MS);
}

async function checkGroup(env: SessionEnv, sessionId: string, tabIds: number[]): Promise<void> {
  const session = await getSession();
  if (session?.id !== sessionId) {
    return;
  }
  for (const tabId of tabIds) {
    const tab = session.tabs.find((t) => t.tabId === tabId);
    const groupId = (await liveTab(tabId))?.groupId ?? null;
    if (tab !== undefined && groupId !== null && groupId !== session.groupId) {
      await leave(session, tab, "removed", env);
    }
  }
}

async function halt(session: SessionState, env: SessionEnv, cause: StopCause): Promise<void> {
  session.halted = true;
  session.stoppedBy = cause;
  for (const tab of session.tabs) {
    clearPause(tab);
  }
  await setSession(session);
  env.halted(session.id);
  for (const tab of session.tabs) {
    await detachTab(tab.tabId);
  }
  await notify(env, session.id, event("stop", null));
}

async function pause(session: SessionState, tab: SessionTab, env: SessionEnv): Promise<void> {
  tab.paused = true;
  tab.blocker = await findBlocker();
  await setSession(session);
  await notify(env, session.id, event("tab.paused", tab.ref, { blocker: tab.blocker }));
  const run = Symbol(tab.ref);
  reattachRuns.set(tab.tabId, run);
  scheduleReattach(env, session.id, tab.tabId, run, 0);
}

function scheduleReattach(env: SessionEnv, sessionId: string, tabId: number, run: symbol, attempt: number): void {
  const delay = REATTACH_DELAYS_MS[attempt] ?? REATTACH_CAP_MS;
  env.clock.setTimeout(() => {
    void serialized(() => retryAttach(env, sessionId, tabId, run, attempt));
  }, delay);
}

async function retryAttach(env: SessionEnv, sessionId: string, tabId: number, run: symbol, attempt: number): Promise<void> {
  const session = await getSession();
  const tab = session?.tabs.find((t) => t.tabId === tabId);
  if (session?.id !== sessionId || session.halted || tab?.paused !== true || reattachRuns.get(tabId) !== run) {
    return;
  }
  if ((await liveTab(tabId)) === null) {
    return;
  }
  const outcome = await reattach(session, tab, env);
  if (outcome === "blocked" || outcome === "failed") {
    scheduleReattach(env, sessionId, tabId, run, attempt + 1);
  }
}

async function reattach(session: SessionState, tab: SessionTab, env: SessionEnv): Promise<Reattach> {
  try {
    await attachTab(tab.tabId);
  } catch (error) {
    return blockedByExtension(error) ? "blocked" : "failed";
  }
  const summary = await describeTab(tab.tabId).catch(() => null);
  if (summary === null) {
    await detachTab(tab.tabId);
    return "failed";
  }
  if ((await checkOrigin(session, tab, summary.origin, env, false)) === "TAB_NOT_IN_SESSION") {
    reattachRuns.delete(tab.tabId);
    return "left";
  }
  if (tab.paused) {
    clearPause(tab);
    await setSession(session);
    await notify(env, session.id, event("tab.resumed", tab.ref));
  }
  return "attached";
}

function clearPause(tab: SessionTab): void {
  tab.paused = false;
  tab.blocker = null;
  reattachRuns.delete(tab.tabId);
}

async function liveTab(tabId: number): Promise<chrome.tabs.Tab | null> {
  try {
    return await chrome.tabs.get(tabId);
  } catch {
    return null;
  }
}

async function checkOrigin(
  session: SessionState,
  tab: SessionTab,
  read: string | null,
  env: SessionEnv,
  prompt: boolean,
): Promise<ErrorCode | null> {
  const origin = await settledOrigin(tab.tabId, read, env);
  if (origin === null || (origin !== tab.origin && !keeps(session, origin))) {
    await offerBack(session, tab, origin, env);
    return "TAB_NOT_IN_SESSION";
  }
  if (origin === tab.origin) {
    if (tab.originUnconfirmed || tab.heldOrigin !== null) {
      tab.originUnconfirmed = false;
      tab.heldOrigin = null;
      await setSession(session);
    }
    return null;
  }
  const { refusal, consent } = targetVerdict(session, origin, null);
  if (refusal === null) {
    await moveTab(session, tab, origin, env);
    return null;
  }
  await hold(session, tab, origin, prompt ? consent : null);
  return refusal;
}

async function settledOrigin(tabId: number, read: string | null, env: SessionEnv): Promise<string | null> {
  let origin = read;
  for (let tries = 0; origin === null && tries < ORIGIN_REREADS; tries++) {
    await new Promise((resolve) => env.clock.setTimeout(() => resolve(undefined), ORIGIN_REREAD_MS));
    origin = await describeTab(tabId, ORIGIN_REREAD_MS).then(
      (summary) => summary.origin,
      () => null,
    );
  }
  return origin;
}

function keeps(session: SessionState, origin: string): boolean {
  return session.level !== "view" && allows(session.sites, origin);
}

async function moveTab(session: SessionState, tab: SessionTab, origin: string, env: SessionEnv): Promise<void> {
  tab.origin = origin;
  forgetPage(tab);
  tab.originUnconfirmed = false;
  tab.heldOrigin = null;
  await setSession(session);
  await notify(env, session.id, event("nav.navigated", tab.ref, { origin }));
}

async function hold(session: SessionState, tab: SessionTab, origin: string, consent: PendingConsent | null): Promise<void> {
  tab.heldOrigin = origin;
  forgetPage(tab);
  tab.originUnconfirmed = false;
  if (consent !== null) {
    session.consents = withConsent(session.consents, consent);
  }
  await setSession(session);
}

async function offerBack(session: SessionState, tab: SessionTab, origin: string | null, env: SessionEnv): Promise<void> {
  await offer(session, tab.tabId, origin);
  await leave(session, tab, "offered", env);
}

async function offer(session: SessionState, tabId: number, origin: string | null): Promise<void> {
  dropOffered(session, tabId);
  session.offered.push({ tabId, origin });
  await setSession(session);
}

function dropOffered(session: SessionState, tabId: number): boolean {
  const before = session.offered.length;
  session.offered = session.offered.filter((o) => o.tabId !== tabId);
  return session.offered.length !== before;
}

async function leave(session: SessionState, tab: SessionTab, how: Leave, env: SessionEnv): Promise<void> {
  session.tabs = session.tabs.filter((t) => t.tabId !== tab.tabId);
  await setSession(session);
  await detachTab(tab.tabId);
  if (how === "detached") {
    await ungroup(tab.tabId);
    await notify(env, session.id, event("debugger.detached", tab.ref, { origin: tab.origin }));
  } else {
    if (how === "offered" || how === "released") {
      await ungroup(tab.tabId);
    }
    await notify(env, session.id, event("tab.removed", tab.ref));
  }
  await endIfEmpty(session, env);
}

async function endIfEmpty(session: SessionState, env: SessionEnv): Promise<void> {
  if (session.tabs.length === 0) {
    await sendClose(env, session.id, "tabs_closed");
    await setSession(null);
  }
}

async function sendClose(env: SessionEnv, session: string, reason: SessionCloseReason): Promise<void> {
  const link = env.link;
  const sent =
    link?.isReady === true &&
    (await link.sendSessionClose(session, reason).then(
      () => true,
      () => false,
    ));
  if (!sent) {
    await addLostSession(session);
  }
}

function holdsPage(tab: SessionTab): boolean {
  return tab.links.length > 0 || tab.elements.length > 0 || tab.passwordFields.length > 0;
}

function forgetPage(tab: SessionTab): void {
  tab.links = [];
  tab.elements = [];
  tab.passwordFields = [];
}

async function ungroup(tabId: number): Promise<void> {
  try {
    await chrome.tabs.ungroup(tabId);
  } catch {
    return;
  }
}

export async function notify(env: SessionEnv, session: string, body: Bodies["event"]): Promise<void> {
  const link = env.link;
  if (link?.isReady === true) {
    await link.sendEvent(session, body).catch(() => undefined);
  }
}

export function event(
  kind: EventKind,
  tab: string | null,
  extra: { origin?: string; title?: string; blocker?: string | null } = {},
): Bodies["event"] {
  return { kind, tab, origin: extra.origin ?? null, title: extra.title ?? null, blocker: extra.blocker ?? null };
}
