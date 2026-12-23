import { isSite, type ErrorCode } from "./protocol.ts";
import { allows, denied } from "./sites.ts";
import type { PendingConsent, SessionState } from "../shared/types.ts";

type Verdict = { refusal: ErrorCode | null; consent: null } | { refusal: "CONSENT_PENDING"; consent: PendingConsent };

export function targetVerdict(
  session: Pick<SessionState, "denied" | "sites" | "allowedAddresses">,
  origin: string,
  address: string | null,
  exactAddress = false,
): Verdict {
  if (denied(origin)) {
    return refused("ORIGIN_DENIED_FIXED");
  }
  if (session.denied.includes(origin)) {
    return refused("CONSENT_DENIED");
  }
  const allowed = exactAddress ? address !== null && session.allowedAddresses.includes(address) : allows(session.sites, origin);
  if (allowed) {
    return refused(null);
  }
  if (session.sites.mode === "list" || !isSite(origin)) {
    return refused("ORIGIN_NOT_ALLOWED");
  }
  return { refusal: "CONSENT_PENDING", consent: { origin, address } };
}

export function framesAllowedBy(session: Pick<SessionState, "denied" | "sites" | "allowedAddresses">): (origin: string) => boolean {
  return (origin) => targetVerdict(session, origin, null).refusal === null;
}

export function screenshotSites(session: Pick<SessionState, "level" | "showActions" | "screenshotSites"> | null): readonly string[] {
  return session?.level === "act" && session.showActions ? session.screenshotSites : [];
}

function refused(refusal: ErrorCode | null): Verdict {
  return { refusal, consent: null };
}
