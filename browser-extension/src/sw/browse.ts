import { checkTarget } from "./consent.ts";
import type { Deadline } from "./deadline.ts";
import { attachTab, CdpTimeout, detachTab, sendCommand } from "./debugger.ts";
import { resolveLink } from "./links.ts";
import { navigateTab, stepHistory, type NavigationEnv } from "./navigation.ts";
import { failure, type Bodies, type ErrorCode, type OpResult } from "./protocol.ts";
import {
  adoptAgentTab,
  confirmRead,
  currentRefusal,
  describeTab,
  groupAgentTab,
  settleNavigation,
  type SessionEnv,
} from "./session.ts";
import { field, numberField } from "./unknown.ts";
import type { SessionTab } from "../shared/types.ts";

export interface BrowseContext {
  env: SessionEnv;
  navigation: NavigationEnv;
  deadline: Deadline;
}

interface Destination {
  url: string;
  entry?: number | null;
  built?: boolean;
  newSite?: boolean;
}

type Reached = { origin: string; title: string; error: null } | { origin: null; title: null; error: ErrorCode };

const SCROLL_SHARE = 0.8;

export async function navigate(sessionId: string, tab: SessionTab, body: Bodies["op.call"], context: BrowseContext): Promise<OpResult> {
  const target =
    body.link === null ? { url: body.url ?? "", error: null } : await resolveLink(tab, body.link, context.deadline.left());
  if (target.error !== null) {
    return failure(target.error);
  }
  return goTo(sessionId, tab, { url: target.url, built: body.link === null, newSite: body.new_site === true }, context);
}

export async function goTo(
  sessionId: string,
  tab: SessionTab,
  to: Destination,
  context: BrowseContext,
): Promise<OpResult> {
  const reached = await follow(tab.tabId, to, context);
  if (reached.error !== null) {
    return failure((await currentRefusal(sessionId, tab.ref)) ?? reached.error);
  }
  const settled = await settleNavigation(sessionId, tab.ref, reached.origin);
  return settled === null ? { result: { tab: tab.ref, origin: reached.origin }, error: null } : failure(settled);
}

export async function openTab(sessionId: string, tab: SessionTab, body: Bodies["op.call"], context: BrowseContext): Promise<OpResult> {
  const target = await resolveLink(tab, body.link ?? "", context.deadline.left());
  if (target.error !== null) {
    return failure(target.error);
  }
  const refused = await checkTarget(target.url, null);
  if (refused !== null) {
    return failure(refused);
  }
  let tabId: number | undefined;
  try {
    const source = await chrome.tabs.get(tab.tabId);
    tabId = (await chrome.tabs.create({ windowId: source.windowId, active: false, url: "about:blank" })).id;
  } catch {
    return failure("TAB_UNAVAILABLE");
  }
  if (tabId === undefined) {
    return failure("TAB_UNAVAILABLE");
  }
  const opened = await openIn(sessionId, tabId, target.url, context);
  if (opened.error !== null) {
    await detachTab(tabId);
    await chrome.tabs.remove(tabId).catch(() => undefined);
    return failure((await currentRefusal(sessionId, null)) ?? opened.error);
  }
  return { result: { tab: opened.ref, origin: opened.origin }, error: null };
}

export async function closeTab(tab: SessionTab): Promise<OpResult> {
  if (!tab.openedByAgent) {
    return failure("TAB_NOT_OPENED_BY_AGENT");
  }
  try {
    await chrome.tabs.remove(tab.tabId);
  } catch {
    return failure("TAB_UNAVAILABLE");
  }
  return { result: { tab: tab.ref }, error: null };
}

export async function scroll(
  sessionId: string,
  tab: SessionTab,
  body: Bodies["op.call"],
  context: BrowseContext,
  at: { x: number; y: number } | null,
): Promise<OpResult> {
  const { deadline } = context;
  try {
    await sendCommand({ tabId: tab.tabId }, "Page.enable", {}, deadline.left());
    const viewport = field(await sendCommand({ tabId: tab.tabId }, "Page.getLayoutMetrics", {}, deadline.left()), "cssVisualViewport");
    const width = numberField(viewport, "clientWidth");
    const height = numberField(viewport, "clientHeight");
    if (width === null || height === null || width <= 0 || height <= 0) {
      return failure("TAB_UNAVAILABLE");
    }
    const delta = Math.round(height * SCROLL_SHARE) * (body.direction === "up" ? -1 : 1);
    const point = at ?? { x: Math.round(width / 2), y: Math.round(height / 2) };
    await sendCommand(
      { tabId: tab.tabId },
      "Input.dispatchMouseEvent",
      { type: "mouseWheel", x: point.x, y: point.y, deltaX: 0, deltaY: delta },
      deadline.left(),
    );
    const live = await describeTab(tab.tabId, deadline.left());
    const refused = await confirmRead(sessionId, tab.ref, live.origin, context.env, true);
    if (refused !== null || live.origin === null) {
      return failure(refused ?? "TAB_NOT_IN_SESSION");
    }
    return { result: { tab: tab.ref, origin: live.origin }, error: null };
  } catch (error) {
    return failure((await currentRefusal(sessionId, tab.ref)) ?? (error instanceof CdpTimeout ? "TIMEOUT" : "TAB_UNAVAILABLE"));
  }
}

async function openIn(
  sessionId: string,
  tabId: number,
  url: string,
  context: BrowseContext,
): Promise<{ ref: string; origin: string; error: null } | { error: ErrorCode }> {
  try {
    await groupAgentTab(sessionId, tabId);
    await attachTab(tabId);
  } catch {
    return { error: "TAB_UNAVAILABLE" };
  }
  const reached = await follow(tabId, { url }, context);
  if (reached.error !== null) {
    return { error: reached.error };
  }
  const ref = await adoptAgentTab(sessionId, tabId, reached.origin, reached.title, context.env);
  return ref === null ? { error: "NO_SESSION" } : { ref, origin: reached.origin, error: null };
}

async function follow(tabId: number, to: Destination, context: BrowseContext): Promise<Reached> {
  const refused = await checkTarget(to.url, to.built === true ? to.url : null, to.newSite === true);
  if (refused !== null) {
    return unreached(refused);
  }
  try {
    const failed =
      to.entry === undefined
        ? await navigateTab(tabId, to.url, context.deadline, context.navigation)
        : await stepHistory(tabId, to.entry, context.deadline, context.navigation);
    if (failed !== null) {
      return unreached(failed);
    }
    const live = await describeTab(tabId, context.deadline.left());
    if (live.origin === null) {
      return unreached("NAVIGATION_FAILED");
    }
    const again = await checkTarget(live.origin, null);
    return again === null ? { origin: live.origin, title: live.title, error: null } : unreached(again);
  } catch (error) {
    return unreached(error instanceof CdpTimeout ? "TIMEOUT" : "TAB_UNAVAILABLE");
  }
}

function unreached(error: ErrorCode): Reached {
  return { origin: null, title: null, error };
}
