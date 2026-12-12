import { BROWSE_OP_DEADLINE_MS } from "./deadline.ts";
import { webOrigin } from "./origin.ts";
import { event, notify, serialized, type SessionEnv } from "./session.ts";
import { getSession, setSession } from "./state.ts";
import { SESSION_KEYS } from "../shared/types.ts";

export interface DownloadCandidate {
  id: number;
  url: string;
  finalUrl?: string;
  referrer?: string;
}

interface DownloadRecord {
  url: string;
  tab: string | null;
  at: number;
}

interface DownloadWindow {
  until: number;
  records: DownloadRecord[];
}

const WINDOW_TAIL_MS = 2_000;
const RECORD_KEEP_MS = 30_000;
const MAX_RECORDS = 50;

let recording: Promise<void> = Promise.resolve();

export async function openDownloadWindow(now: number): Promise<void> {
  const current = await readWindow();
  const records = (current?.records ?? []).filter((r) => r.at >= now - RECORD_KEEP_MS);
  await writeWindow({ until: now + BROWSE_OP_DEADLINE_MS + WINDOW_TAIL_MS, records });
}

export async function closeDownloadWindow(now: number): Promise<void> {
  const current = await readWindow();
  if (current !== null) {
    await writeWindow({ ...current, until: Math.min(current.until, now + WINDOW_TAIL_MS) });
  }
}

export function downloadAnnounced(tabId: number, url: string, now: number): void {
  recording = recording.then(() => record(tabId, url, now)).catch(() => undefined);
}

export function determineFilename(item: DownloadCandidate, suggest: () => void, env: SessionEnv, now: () => number): boolean {
  void blockedBy(item, now()).then(
    (blocked) => (blocked === undefined ? suggest() : cancel(item, blocked, env)),
    () => suggest(),
  );
  return true;
}

async function record(tabId: number, url: string, now: number): Promise<void> {
  const current = await readWindow();
  if (current === null || now > current.until) {
    return;
  }
  const tab = (await getSession())?.tabs.find((t) => t.tabId === tabId)?.ref ?? null;
  await writeWindow({ ...current, records: [...current.records, { url, tab, at: now }].slice(-MAX_RECORDS) });
}

async function blockedBy(item: DownloadCandidate, now: number): Promise<{ tab: string | null } | undefined> {
  await recording;
  const current = await readWindow();
  if (current === null || now > current.until) {
    return undefined;
  }
  const recorded = current.records.find((r) => r.url === item.url || r.url === item.finalUrl);
  if (recorded !== undefined) {
    return { tab: recorded.tab };
  }
  const referrer = webOrigin(item.referrer ?? "");
  const session = await getSession();
  return referrer !== null && session?.tabs.some((t) => t.origin === referrer || t.heldOrigin === referrer) === true ? { tab: null } : undefined;
}

async function cancel(item: DownloadCandidate, blocked: { tab: string | null }, env: SessionEnv): Promise<void> {
  await chrome.downloads.cancel(item.id);
  await serialized(async () => {
    const session = await getSession();
    if (session === null) {
      return;
    }
    session.downloadBlocked = true;
    await setSession(session);
    await notify(env, session.id, event("download.blocked", blocked.tab));
  });
}

async function readWindow(): Promise<DownloadWindow | null> {
  const items = await chrome.storage.session.get(SESSION_KEYS.downloadWindow);
  return (items[SESSION_KEYS.downloadWindow] as DownloadWindow | undefined) ?? null;
}

async function writeWindow(window: DownloadWindow): Promise<void> {
  await chrome.storage.session.set({ [SESSION_KEYS.downloadWindow]: window });
}
