import type { PendingConsent } from "../shared/types.ts";

const MAX_PENDING_CONSENTS = 20;

export function withConsent(pending: readonly PendingConsent[], consent: PendingConsent): PendingConsent[] {
  const address = consent.address ?? pending.find((c) => c.origin === consent.origin)?.address ?? null;
  return [...pending.filter((c) => c.origin !== consent.origin), { ...consent, address }].slice(-MAX_PENDING_CONSENTS);
}
