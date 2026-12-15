import sitesFixture from "../../../crates/browser-protocol/fixtures/sites-v1.json" with { type: "json" };
import type { SitesPolicy } from "./protocol.ts";

const DENYLIST: readonly string[] = sitesFixture.denylist;

export function allows(policy: SitesPolicy, origin: string): boolean {
  return !denied(origin) && policy.rules.some((rule) => matches(rule, origin));
}

export function denied(origin: string): boolean {
  const host = hostOf(origin);
  return host !== null && DENYLIST.some((entry) => (entry.startsWith("*.") ? within(host, entry.slice(2)) : host === entry));
}

function matches(rule: string, origin: string): boolean {
  if (!rule.startsWith("*.")) {
    return rule === origin;
  }
  const host = origin.startsWith("https://") ? origin.slice("https://".length) : null;
  return host !== null && !host.includes(":") && within(host, rule.slice(2));
}

function hostOf(origin: string): string | null {
  const separator = origin.indexOf("://");
  if (separator === -1) {
    return null;
  }
  const authority = origin.slice(separator + 3);
  return authority.split(":")[0] ?? authority;
}

function within(host: string, domain: string): boolean {
  return host === domain || host.endsWith(`.${domain}`);
}
