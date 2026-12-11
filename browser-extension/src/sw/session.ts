import { attachTab, detachTab, sendCommand } from "./debugger.ts";
import { webOrigin } from "./origin.ts";
import { truncateTitle, type Bodies } from "./protocol.ts";
import { addLostSession, getPendingTabs, getSession, setPendingTabs, setSession } from "./state.ts";
import type { SessionState, SessionTab } from "../shared/types.ts";

export const GROUP_TITLE_PREFIX = "Speedwave: ";

export interface SessionLink {
  readonly isReady: boolean;
  requestSession(): Promise<void>;
  sendEvent(session: string, body: Bodies["event"]): Promise<void>;
}

let queue: Promise<unknown> = Promise.resolve();

export function serialized<T>(run: () => Promise<T>): Promise<T> {
  const result = queue.then(run);
  queue = result.catch(() => undefined);
  return result;
}

export interface TargetSummary {
  origin: string | null;
  title: string;
}

export async function describeTab(tabId: number, timeoutMs?: number): Promise<TargetSummary> {
  const response = (await sendCommand(tabId, "Target.getTargetInfo", {}, timeoutMs)) as {
    targetInfo?: { url?: unknown; title?: unknown };
  };
  const url = typeof response.targetInfo?.url === "string" ? response.targetInfo.url : "";
  const title = typeof response.targetInfo?.title === "string" ? response.targetInfo.title : "";
  return { origin: webOrigin(url), title: truncateTitle(title) };
}

async function notify(link: SessionLink | null, session: string, body: Bodies["event"]): Promise<void> {
  if (link?.isReady === true) {
    await link.sendEvent(session, body);
  }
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
  await chrome.tabGroups.update(groupId, { title: `${GROUP_TITLE_PREFIX}${session.projectLabel}` });
  return groupId;
}

async function ungroup(tabId: number): Promise<void> {
  try {
    await chrome.tabs.ungroup(tabId);
  } catch {
    return;
  }
}

async function addToSession(session: SessionState, tabId: number, link: SessionLink | null): Promise<SessionTab> {
  session.groupId = await groupTab(session, tabId);
  await setSession(session);
  try {
    await attachTab(tabId);
  } catch (error) {
    await ungroup(tabId);
    throw error;
  }
  let summary: TargetSummary;
  try {
    summary = await describeTab(tabId);
  } catch (error) {
    await detachTab(tabId);
    await ungroup(tabId);
    throw error;
  }
  if (summary.origin === null) {
    await detachTab(tabId);
    await ungroup(tabId);
    throw new Error("Only web pages can be added");
  }
  const tab: SessionTab = { ref: `t${session.nextRef}`, tabId, origin: summary.origin, title: summary.title };
  session.nextRef += 1;
  session.tabs.push(tab);
  await setSession(session);
  await notify(link, session.id, { kind: "tab.added", tab: tab.ref, origin: tab.origin, title: tab.title, blocker: null });
  return tab;
}

export type AddTabOutcome = "added" | "already_in_session" | "session_requested" | "queued_for_session";

export function addTab(tabId: number, link: SessionLink | null): Promise<AddTabOutcome> {
  return serialized(async () => {
    const tab = await chrome.tabs.get(tabId);
    if (tab.incognito) {
      throw new Error("Incognito tabs cannot be added");
    }
    const session = await getSession();
    if (session === null) {
      if (link?.isReady !== true) {
        throw new Error("Speedwave Desktop is not connected");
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
        await link.requestSession();
      } catch (error) {
        await setPendingTabs(null);
        throw error;
      }
      return "session_requested";
    }
    if (session.tabs.some((t) => t.tabId === tabId)) {
      return "already_in_session";
    }
    await addToSession(session, tabId, link);
    return "added";
  });
}

export function openSession(id: string, body: Bodies["session.open"], link: SessionLink | null): Promise<void> {
  return serialized(async () => {
    const previous = await getSession();
    if (previous !== null) {
      await releaseTabs(previous);
    }
    const session: SessionState = {
      id,
      projectLabel: body.project_label,
      level: body.level,
      groupId: null,
      nextRef: 1,
      tabs: [],
    };
    await setSession(session);
    const pending = (await getPendingTabs()) ?? [];
    await setPendingTabs(null);
    let failure: unknown = null;
    for (const tabId of pending) {
      try {
        await addToSession(session, tabId, link);
      } catch (error) {
        failure ??= error;
      }
    }
    if (failure !== null) {
      throw failure;
    }
  });
}

async function releaseTabs(session: SessionState): Promise<void> {
  for (const tab of session.tabs) {
    await detachTab(tab.tabId);
    await ungroup(tab.tabId);
  }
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

async function dropTab(tabId: number): Promise<{ session: SessionState; tab: SessionTab } | null> {
  const session = await getSession();
  const tab = session?.tabs.find((t) => t.tabId === tabId);
  if (session === null || tab === undefined) {
    return null;
  }
  session.tabs = session.tabs.filter((t) => t.tabId !== tabId);
  await setSession(session);
  return { session, tab };
}

export function tabClosed(tabId: number, link: SessionLink | null): Promise<void> {
  return serialized(async () => {
    const dropped = await dropTab(tabId);
    if (dropped !== null) {
      await notify(link, dropped.session.id, { kind: "tab.removed", tab: dropped.tab.ref, origin: null, title: null, blocker: null });
    }
  });
}

export function tabUpdated(tabId: number, change: chrome.tabs.OnUpdatedInfo, link: SessionLink | null): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    const tab = session?.tabs.find((t) => t.tabId === tabId);
    if (session === null || tab === undefined) {
      return;
    }
    if (change.groupId !== undefined && change.groupId !== session.groupId) {
      await dropTab(tabId);
      await detachTab(tabId);
      await notify(link, session.id, { kind: "tab.removed", tab: tab.ref, origin: null, title: null, blocker: null });
      return;
    }
    if (change.status === "complete") {
      let summary: TargetSummary;
      try {
        summary = await describeTab(tabId);
      } catch {
        return;
      }
      if (summary.origin !== null && summary.origin !== tab.origin) {
        tab.origin = summary.origin;
        tab.title = summary.title;
        await setSession(session);
        await notify(link, session.id, { kind: "nav.navigated", tab: tab.ref, origin: tab.origin, title: null, blocker: null });
      }
    }
  });
}

async function tabExists(tabId: number): Promise<boolean> {
  try {
    await chrome.tabs.get(tabId);
    return true;
  } catch {
    return false;
  }
}

export function debuggerDetached(tabId: number, link: SessionLink | null): Promise<void> {
  return serialized(async () => {
    const dropped = await dropTab(tabId);
    if (dropped === null) {
      return;
    }
    const { session, tab } = dropped;
    if (await tabExists(tabId)) {
      await ungroup(tabId);
      await notify(link, session.id, { kind: "debugger.detached", tab: tab.ref, origin: tab.origin, title: null, blocker: null });
    } else {
      await notify(link, session.id, { kind: "tab.removed", tab: tab.ref, origin: null, title: null, blocker: null });
    }
  });
}
