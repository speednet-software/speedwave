import type { SessionState } from "../shared/types.ts";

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
  try {
    await chrome.action.setBadgeText({ text: badgeText(shown, running) });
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
