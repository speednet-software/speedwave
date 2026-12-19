import { isSite, type ErrorCode } from "./protocol.ts";
import { allows, denied } from "./sites.ts";
import type { PendingConsent, SessionState } from "../shared/types.ts";

type Verdict = { refusal: ErrorCode | null; consent: null } | { refusal: "CONSENT_PENDING"; consent: PendingConsent };

export function targetVerdict(session: Pick<SessionState, "denied" | "sites">, origin: string, address: string | null): Verdict {
  if (denied(origin)) {
    return refused("ORIGIN_DENIED_FIXED");
  }
  if (session.denied.includes(origin)) {
    return refused("CONSENT_DENIED");
  }
  if (allows(session.sites, origin)) {
    return refused(null);
  }
  if (session.sites.mode === "list" || !isSite(origin)) {
    return refused("ORIGIN_NOT_ALLOWED");
  }
  return { refusal: "CONSENT_PENDING", consent: { origin, address } };
}

function refused(refusal: ErrorCode | null): Verdict {
  return { refusal, consent: null };
}
