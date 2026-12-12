import { webOrigin } from "./origin.ts";
import { isSite, MAX_SITE_RULES, type ErrorCode } from "./protocol.ts";
import { event, notify, serialized, type SessionEnv } from "./session.ts";
import { allows, denied } from "./sites.ts";
import { addConfirmedOrigin, getConfirmedOrigins, getSession, setSession } from "./state.ts";
import type { PendingConsent, SessionState } from "../shared/types.ts";

const MAX_PENDING_CONSENTS = 20;
const MAX_DENIED_ORIGINS = 100;

export function checkTarget(url: string): Promise<ErrorCode | null> {
  return serialized(async () => {
    const session = await getSession();
    if (session === null) {
      return "NO_SESSION";
    }
    const origin = webOrigin(url);
    return origin === null ? "ORIGIN_DENIED_FIXED" : originRefusal(session, origin);
  });
}

export async function originRefusal(session: SessionState, origin: string): Promise<ErrorCode | null> {
  if (denied(origin)) {
    return "ORIGIN_DENIED_FIXED";
  }
  if (session.denied.includes(origin)) {
    return "CONSENT_DENIED";
  }
  if (allows(session.sites, origin)) {
    if ((await getConfirmedOrigins()).includes(origin)) {
      return null;
    }
    await askFor(session, { origin, mode: "first_use" });
    return "CONSENT_PENDING";
  }
  if (session.sites.mode === "list" || !isSite(origin)) {
    return "ORIGIN_NOT_ALLOWED";
  }
  await askFor(session, { origin, mode: "ask" });
  return "CONSENT_PENDING";
}

export function decideConsent(origin: string, allow: boolean, env: SessionEnv): Promise<void> {
  return serialized(async () => {
    const session = await getSession();
    const pending = session?.consents.find((c) => c.origin === origin);
    if (session === null || pending === undefined) {
      throw new Error("No site with this name is waiting for approval.");
    }
    session.consents = session.consents.filter((c) => c.origin !== origin);
    if (!allow) {
      session.denied = [...session.denied.filter((o) => o !== origin), origin].slice(-MAX_DENIED_ORIGINS);
      await setSession(session);
      return;
    }
    const known = (await getConfirmedOrigins()).includes(origin);
    await addConfirmedOrigin(origin);
    if (pending.mode === "ask") {
      if (!session.sites.rules.includes(origin) && session.sites.rules.length < MAX_SITE_RULES) {
        session.sites = { ...session.sites, rules: [...session.sites.rules, origin] };
      }
      session.unsettledSites = [...session.unsettledSites.filter((o) => o !== origin), ...(known ? [] : [origin])];
    }
    await setSession(session);
    await notify(env, session.id, event("site.approved", null, { origin }));
  });
}

async function askFor(session: SessionState, consent: PendingConsent): Promise<void> {
  const others = session.consents.filter((c) => c.origin !== consent.origin);
  session.consents = [...others, consent].slice(-MAX_PENDING_CONSENTS);
  await setSession(session);
}
