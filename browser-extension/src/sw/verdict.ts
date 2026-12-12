import { isSite, type ErrorCode } from "./protocol.ts";
import { allows, denied } from "./sites.ts";
import type { PendingConsent, SessionState } from "../shared/types.ts";

export function targetVerdict(
  session: Pick<SessionState, "denied" | "sites">,
  origin: string,
  confirmed: readonly string[],
): ErrorCode | PendingConsent | null {
  if (denied(origin)) {
    return "ORIGIN_DENIED_FIXED";
  }
  if (session.denied.includes(origin)) {
    return "CONSENT_DENIED";
  }
  if (allows(session.sites, origin)) {
    return confirmed.includes(origin) ? null : { origin, mode: "first_use" };
  }
  if (session.sites.mode === "list" || !isSite(origin)) {
    return "ORIGIN_NOT_ALLOWED";
  }
  return { origin, mode: "ask" };
}
