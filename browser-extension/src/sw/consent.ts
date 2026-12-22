import { addHistory } from "./act-panel.ts";
import { withConsent } from "./consent-queue.ts";
import { webOrigin } from "./origin.ts";
import { MAX_SITE_RULES, type ErrorCode } from "./protocol.ts";
import { event, notify, serialized, type SessionEnv } from "./session.ts";
import { getSession, setSession } from "./state.ts";
import { targetVerdict } from "./verdict.ts";
import { siteDescription } from "../shared/descriptions.ts";

const MAX_DENIED_ORIGINS = 100;
const MAX_ALLOWED_ADDRESSES = 20;

export function checkTarget(url: string, address: string | null, exactAddress = false): Promise<ErrorCode | null> {
  return serialized(async () => {
    const session = await getSession();
    if (session === null) {
      return "NO_SESSION";
    }
    const origin = webOrigin(url);
    if (origin === null) {
      return "ORIGIN_DENIED_FIXED";
    }
    const { refusal, consent } = targetVerdict(session, origin, address, exactAddress);
    if (consent !== null) {
      session.consents = withConsent(session.consents, consent);
      await setSession(session);
    }
    if (refusal === null && exactAddress) {
      session.allowedAddresses = session.allowedAddresses.filter((a) => a !== address);
      await setSession(session);
    }
    return refusal;
  });
}

export function askAboutSite(sessionId: string, origin: string): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    if (session?.id !== sessionId || session.halted) {
      return;
    }
    const { consent } = targetVerdict(session, origin, null);
    if (consent !== null) {
      session.consents = withConsent(session.consents, consent);
      await setSession(session);
    }
  });
}

export function decideConsent(origin: string, address: string | null, allow: boolean, env: SessionEnv, now: number): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    const pending = session?.consents.find((c) => c.origin === origin);
    if (session === null || pending === undefined) {
      throw new Error("No site with this name is waiting for approval.");
    }
    if (allow && pending.address !== address) {
      throw new Error("The request changed. Read it again before you answer.");
    }
    session.consents = session.consents.filter((c) => c.origin !== origin);
    if (!allow) {
      session.denied = [...session.denied.filter((o) => o !== origin), origin].slice(-MAX_DENIED_ORIGINS);
      await setSession(session);
      await addHistory({ session: session.id, text: siteDescription(origin), outcome: "denied", origin, at: now });
      if (session.sensitivePages !== null) {
        await notify(env, session.id, event("site.denied", null, { origin }));
      }
      return;
    }
    if (!session.sites.rules.includes(origin) && session.sites.rules.length < MAX_SITE_RULES) {
      session.sites = { ...session.sites, rules: [...session.sites.rules, origin] };
    }
    session.unsettledSites = [...session.unsettledSites.filter((o) => o !== origin), origin];
    if (address !== null) {
      session.allowedAddresses = [...session.allowedAddresses.filter((a) => a !== address), address].slice(-MAX_ALLOWED_ADDRESSES);
    }
    await setSession(session);
    await notify(env, session.id, event("site.approved", null, { origin }));
  });
}
