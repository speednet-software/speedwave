import { showWaitingActions } from "./badge.ts";
import { SESSION_KEYS, type ActionRequest, type ActionView, type ActState, type HistoryEntry, type UserStepNote } from "../shared/types.ts";

const MAX_REQUESTS = 20;
const MAX_HISTORY = 50;

const state: ActState = { requests: [], steps: [], now: null, history: [] };

export function showRequest(request: ActionRequest): Promise<void> {
  const at = state.requests.findIndex((r) => r.consentId === request.consentId);
  if (at === -1) {
    state.requests = [...state.requests, request].slice(-MAX_REQUESTS);
  } else {
    state.requests = state.requests.map((r, i) => (i === at ? request : r));
  }
  return publish();
}

export function shownRequest(consentId: string): ActionRequest | null {
  return state.requests.find((r) => r.consentId === consentId) ?? null;
}

export function closeRequests(keep: (request: ActionRequest) => boolean): Promise<void> {
  const kept = state.requests.filter(keep);
  if (kept.length === state.requests.length) {
    return Promise.resolve();
  }
  state.requests = kept;
  return publish();
}

export function showStep(note: UserStepNote): Promise<void> {
  state.steps = [...otherSteps(note.session, note.tab), note];
  return publish();
}

export function clearStep(session: string, tab: string): Promise<void> {
  const others = otherSteps(session, tab);
  if (others.length === state.steps.length) {
    return Promise.resolve();
  }
  state.steps = others;
  return publish();
}

export function forgetSteps(keep: (sessionId: string) => boolean): Promise<void> {
  state.steps = state.steps.filter((s) => keep(s.session));
  return publish();
}

export function showNow(session: string, view: ActionView | null): Promise<void> {
  state.now = view === null ? null : { session, view };
  return publish();
}

export function addHistory(entry: Omit<HistoryEntry, "count">): Promise<void> {
  const kept = state.history.filter((h) => h.session === entry.session);
  const last = kept.at(-1);
  if (last?.text === entry.text && last.outcome === entry.outcome && last.origin === entry.origin) {
    state.history = [...kept.slice(0, -1), { ...last, count: last.count + 1, at: entry.at }];
  } else {
    state.history = [...kept, { ...entry, count: 1 }].slice(-MAX_HISTORY);
  }
  return publish();
}

export function forgetHistory(): Promise<void> {
  if (state.history.length === 0) {
    return Promise.resolve();
  }
  state.history = [];
  return publish();
}

export function resetActPanel(): Promise<void> {
  state.requests = [];
  state.steps = [];
  state.now = null;
  state.history = [];
  return publish();
}

function otherSteps(session: string, tab: string): UserStepNote[] {
  return state.steps.filter((s) => s.session !== session || s.tab !== tab);
}

async function publish(): Promise<void> {
  const snapshot = structuredClone(state);
  await chrome.storage.session.set({ [SESSION_KEYS.act]: snapshot });
  await showWaitingActions(snapshot.requests.map((r) => r.session));
}
