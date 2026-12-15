import { isSite, type ErrorCode } from "./protocol.ts";
import { allows, denied } from "./sites.ts";
import type { PendingConsent, SessionState } from "../shared/types.ts";

type Verdict = { refusal: ErrorCode | null; consent: null } | { refusal: "CONSENT_PENDING"; consent: PendingConsent };

export function targetVerdict(session: Pick<SessionState, "denied" | "sites">, origin: string, confirmed: readonly string[]): Verdict {
  if (denied(origin)) {
    return refused("ORIGIN_DENIED_FIXED");
  }
  if (session.denied.includes(origin)) {
    return refused("CONSENT_DENIED");
  }
  if (allows(session.sites, origin)) {
    return confirmed.includes(origin) ? refused(null) : waits({ origin, mode: "first_use" });
  }
  if (session.sites.mode === "list" || !isSite(origin)) {
    return refused("ORIGIN_NOT_ALLOWED");
  }
  return waits({ origin, mode: "ask" });
}

function refused(refusal: ErrorCode | null): Verdict {
  return { refusal, consent: null };
}

function waits(consent: PendingConsent): Verdict {
  return { refusal: "CONSENT_PENDING", consent };
}
