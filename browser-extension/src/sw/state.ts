import { showSession } from "./badge.ts";
import { LOCAL_KEYS, SESSION_KEYS, type LinkStatus, type SessionState } from "../shared/types.ts";

const MAX_CONFIRMED_ORIGINS = 1000;

async function readSession<T>(key: string, fallback: T): Promise<T> {
  const items = await chrome.storage.session.get(key);
  return (items[key] as T | undefined) ?? fallback;
}

async function readLocal<T>(key: string, fallback: T): Promise<T> {
  const items = await chrome.storage.local.get(key);
  return (items[key] as T | undefined) ?? fallback;
}

export async function setLinkStatus(status: LinkStatus): Promise<void> {
  await chrome.storage.session.set({ [SESSION_KEYS.link]: status });
}

export async function getLinkStatus(): Promise<LinkStatus> {
  return readSession<LinkStatus>(SESSION_KEYS.link, { state: "disconnected", code: null, error: null });
}

export async function getSession(): Promise<SessionState | null> {
  return readSession<SessionState | null>(SESSION_KEYS.session, null);
}

export async function setSession(session: SessionState | null): Promise<void> {
  if (session === null) {
    await chrome.storage.session.remove(SESSION_KEYS.session);
  } else {
    await chrome.storage.session.set({ [SESSION_KEYS.session]: session });
  }
  await showSession(session);
}

export async function getActiveProject(): Promise<string | null | undefined> {
  const items = await chrome.storage.session.get(SESSION_KEYS.activeProject);
  return items[SESSION_KEYS.activeProject] as string | null | undefined;
}

export async function setActiveProject(label: string | null): Promise<void> {
  await chrome.storage.session.set({ [SESSION_KEYS.activeProject]: label });
}

export async function forgetActiveProject(): Promise<void> {
  await chrome.storage.session.remove(SESSION_KEYS.activeProject);
}

export async function getPendingTabs(): Promise<number[] | null> {
  return readSession<number[] | null>(SESSION_KEYS.pendingTabs, null);
}

export async function setPendingTabs(tabIds: number[] | null): Promise<void> {
  if (tabIds === null) {
    await chrome.storage.session.remove(SESSION_KEYS.pendingTabs);
  } else {
    await chrome.storage.session.set({ [SESSION_KEYS.pendingTabs]: tabIds });
  }
}

export async function getLostSessions(): Promise<string[]> {
  return readSession<string[]>(SESSION_KEYS.lostSessions, []);
}

export async function addLostSession(id: string): Promise<void> {
  const lost = await getLostSessions();
  if (!lost.includes(id)) {
    await chrome.storage.session.set({ [SESSION_KEYS.lostSessions]: [...lost, id].slice(-16) });
  }
}

export async function clearLostSessions(ids: string[]): Promise<void> {
  const lost = await getLostSessions();
  await chrome.storage.session.set({ [SESSION_KEYS.lostSessions]: lost.filter((id) => !ids.includes(id)) });
}

export async function getAgentNavigations(): Promise<Record<string, number>> {
  return readSession<Record<string, number>>(SESSION_KEYS.agentNavigations, {});
}

export async function setAgentNavigation(tabId: number, until: number | null): Promise<void> {
  const marks = await getAgentNavigations();
  if (until === null) {
    delete marks[String(tabId)];
  } else {
    marks[String(tabId)] = until;
  }
  await chrome.storage.session.set({ [SESSION_KEYS.agentNavigations]: marks });
}

export async function getConfirmedOrigins(): Promise<string[]> {
  return readLocal<string[]>(LOCAL_KEYS.confirmedOrigins, []);
}

export async function addConfirmedOrigin(origin: string): Promise<void> {
  const confirmed = (await getConfirmedOrigins()).filter((o) => o !== origin);
  await chrome.storage.local.set({ [LOCAL_KEYS.confirmedOrigins]: [...confirmed, origin].slice(-MAX_CONFIRMED_ORIGINS) });
}

export async function removeConfirmedOrigin(origin: string): Promise<void> {
  const confirmed = (await getConfirmedOrigins()).filter((o) => o !== origin);
  await chrome.storage.local.set({ [LOCAL_KEYS.confirmedOrigins]: confirmed });
}

export async function getPairingId(): Promise<string | null> {
  return readLocal<string | null>(LOCAL_KEYS.pairingId, null);
}

export async function setPairingId(id: string | null): Promise<void> {
  if (id === null) {
    await chrome.storage.local.remove(LOCAL_KEYS.pairingId);
  } else {
    await chrome.storage.local.set({ [LOCAL_KEYS.pairingId]: id });
  }
}

export async function getOrCreateInstallId(): Promise<string> {
  const existing = await readLocal<string | null>(LOCAL_KEYS.installId, null);
  if (existing !== null) {
    return existing;
  }
  const id = globalThis.crypto.randomUUID();
  await chrome.storage.local.set({ [LOCAL_KEYS.installId]: id });
  return id;
}

export async function getReconnectFailures(): Promise<number> {
  return readSession<number>(SESSION_KEYS.reconnectFailures, 0);
}

export async function setReconnectFailures(count: number): Promise<void> {
  await chrome.storage.session.set({ [SESSION_KEYS.reconnectFailures]: count });
}
