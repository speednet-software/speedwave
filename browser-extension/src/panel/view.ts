import { hostOf } from "../sw/origin.ts";
import type { Level, SitesMode } from "../sw/protocol.ts";
import type { LinkState, PendingConsent, SessionState, StopCause } from "../shared/types.ts";

interface ConsentCopy {
  host: string;
  body: string;
  allow: string;
  deny: string;
}

const STATE_TEXT: Record<LinkState, string> = {
  disconnected: "Not connected to Speedwave Desktop.",
  connecting: "Connecting to Speedwave Desktop...",
  host_missing:
    "Speedwave Desktop is not reachable from this browser. Turn on the Browser integration in a project in Speedwave Desktop, or install Speedwave Desktop.",
  host_forbidden: "Speedwave Desktop does not accept this build of the extension.",
  desktop_unavailable: "Speedwave Desktop is not running.",
  unpaired: "This browser is not paired with Speedwave Desktop yet.",
  pairing: "Pairing...",
  code: "Type this code in Speedwave Desktop:",
  authenticating: "Checking the pairing...",
  ready: "Connected",
  update_extension: "Update the Speedwave extension to work with this Speedwave Desktop.",
  update_desktop: "Update Speedwave Desktop to work with this extension.",
  failed: "The connection to Speedwave Desktop failed.",
};

const LEVEL_TEXT: Record<Level, string> = {
  view: "View only",
  browse: "Browse",
  act: "Browse and act",
};

const SITES_TEXT: Record<SitesMode, string> = {
  list: "only sites on the list",
  ask: "asks about new sites",
};

const STOP_TEXT: Record<StopCause, string> = {
  person: "Paused. The agent cannot read the tabs until you resume.",
  chrome_bar: "Paused because Cancel was pressed on Chrome's debugging bar. The agent cannot read the tabs until you resume.",
};

const ERROR_TEXT: Record<string, string> = {
  NO_PROJECT: "The project in Speedwave Desktop changed. Check the project below and add the tab again.",
  ORIGIN_DENIED_FIXED: "This site cannot be added to a session.",
  SESSION_BUSY: "Another project already has a session in this browser. End it first.",
  PAIRING_REVOKED: "Speedwave Desktop removed the pairing with this browser. Pair again.",
  NOT_PAIRED: "This browser is not paired with Speedwave Desktop.",
  AUTH_FAILED: "Speedwave Desktop did not accept this browser's pairing. Pair again.",
  BAD_MAC: "Speedwave Desktop did not accept this browser's pairing. Pair again.",
  PAIRING_NOT_STARTED: "Start the pairing in Speedwave Desktop first.",
  INTEGRATION_DISABLED: "The Browser integration is off in this project in Speedwave Desktop.",
  DISABLED_BY_ORGANIZATION: "Your organization turned off the Browser integration.",
  DISABLED_BY_POLICY: "A policy in Speedwave Desktop turned off the Browser integration.",
  INSTANCE_NOT_ALLOWED: "This Speedwave Desktop does not accept this browser.",
  UPDATE_DESKTOP: "Update Speedwave Desktop to work with this extension.",
  UPDATE_EXTENSION: "Update the Speedwave extension to work with this Speedwave Desktop.",
  TAB_UNAVAILABLE: "This tab cannot be added. Reload it and try again.",
  TIMEOUT: "Speedwave Desktop did not answer in time. Try again.",
};

export const FLASH_MS = 4000;

export function linkText(state: LinkState): string {
  return STATE_TEXT[state];
}

export function errorText(code: string): string {
  const text = ERROR_TEXT[code];
  return text === undefined ? `Something went wrong (${code}).` : `${text} (${code})`;
}

export function sessionSummary(session: Pick<SessionState, "projectLabel" | "level" | "sites">): string {
  return `${session.projectLabel} · ${LEVEL_TEXT[session.level]} · ${SITES_TEXT[session.sites.mode]}`;
}

export function stopText(cause: StopCause | null): string {
  return STOP_TEXT[cause ?? "person"];
}

export function consentCopy(consent: PendingConsent, projectLabel: string): ConsentCopy {
  const host = hostOf(consent.origin);
  if (consent.mode === "first_use") {
    return {
      host,
      body: `The agent wants to open ${host} for the first time in this browser. It is on the site list of ${projectLabel}. You approve each site once.`,
      allow: "Allow",
      deny: "Deny for this session",
    };
  }
  return {
    host,
    body: `${host} is not on the site list of ${projectLabel}. Allowing adds it to that list in Speedwave Desktop. Read the site name before you approve.`,
    allow: "Allow and add to project",
    deny: "Deny for this session",
  };
}
