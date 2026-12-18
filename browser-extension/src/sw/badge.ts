import { hostOf } from "./origin.ts";
import type { SessionState } from "../shared/types.ts";

const BADGE_COLORS: Record<string, string> = {
  "!": "#b3261e",
  "?": "#b26a00",
  II: "#6e6e73",
};
const DEFAULT_BADGE_COLOR = "#0a66c2";

let shown: SessionState | null = null;
let running = 0;

export async function showSession(session: SessionState | null): Promise<void> {
  shown = session;
  await paint();
}

export async function trackOp<T>(run: () => Promise<T>): Promise<T> {
  running += 1;
  await paint();
  try {
    return await run();
  } finally {
    running -= 1;
    await paint();
  }
}

async function paint(): Promise<void> {
  const text = badgeText(shown, running);
  try {
    await chrome.action.setBadgeText({ text });
    await chrome.action.setBadgeBackgroundColor({ color: BADGE_COLORS[text] ?? DEFAULT_BADGE_COLOR });
    await chrome.action.setTitle({ title: badgeTitle(shown, running) });
  } catch {
    return;
  }
}

export function badgeText(session: SessionState | null, running: number): string {
  if (session?.halted === true) {
    return "!";
  }
  if ((session?.consents.length ?? 0) > 0) {
    return "?";
  }
  if (session?.tabs.some((t) => t.paused) === true) {
    return "II";
  }
  return running > 0 ? "..." : "";
}

export function badgeTitle(session: SessionState | null, running: number): string {
  if (session === null) {
    return running > 0 ? "Speedwave: the agent is working" : "Speedwave";
  }
  if (session.halted) {
    return `Speedwave: ${session.projectLabel} is paused`;
  }
  const [first, ...rest] = session.consents;
  if (first !== undefined) {
    const more = rest.length > 0 ? ` and ${rest.length} more` : "";
    return `Speedwave: approve ${hostOf(first.origin)}${more}`;
  }
  if (session.tabs.some((t) => t.paused)) {
    return `Speedwave: another extension paused the agent`;
  }
  return running > 0 ? `Speedwave: the agent is working in ${session.projectLabel}` : `Speedwave: ${session.projectLabel}`;
}
