import { showOffer, takeOffer } from "./act-panel.ts";
import { event, serialized, type SessionEnv } from "./session.ts";
import { getSession } from "./state.ts";
import type { SessionTab } from "../shared/types.ts";

export async function offerScreenshots(sessionId: string, tab: SessionTab, origins: readonly string[], env: SessionEnv): Promise<void> {
  if (env.link?.announcesScreenshots !== true) {
    return;
  }
  for (const origin of origins) {
    await showOffer({ session: sessionId, tab: tab.ref, origin, tabOrigin: tab.origin });
  }
}

export async function answerOffer(origin: string, setUp: boolean, env: SessionEnv): Promise<void> {
  const link = env.link;
  if (setUp && (link?.isReady !== true || !link.announcesScreenshots)) {
    throw new Error("Connect to Speedwave Desktop first.");
  }
  const session = await serialized(getSession);
  const offer = session === null ? null : await takeOffer(session.id, origin);
  if (offer === null) {
    throw new Error("This request is no longer waiting for your decision.");
  }
  if (setUp) {
    await link?.sendEvent(offer.session, event("screenshots.request", null, { origin: offer.origin }));
  }
}
