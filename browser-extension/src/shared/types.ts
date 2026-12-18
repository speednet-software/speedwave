import type { Level, SitesPolicy } from "../sw/protocol.ts";

export const LINK_STATES = [
  "disconnected",
  "connecting",
  "host_missing",
  "host_forbidden",
  "desktop_unavailable",
  "unpaired",
  "pairing",
  "code",
  "authenticating",
  "ready",
  "update_extension",
  "update_desktop",
  "failed",
] as const;
export type LinkState = (typeof LINK_STATES)[number];

export interface LinkStatus {
  state: LinkState;
  code: string | null;
  error: string | null;
}

export interface SessionTab {
  ref: string;
  tabId: number;
  origin: string;
  title: string;
  paused: boolean;
  blocker: string | null;
  originUnconfirmed: boolean;
  heldOrigin: string | null;
  openedByAgent: boolean;
  links: number[];
  elements: ElementRef[];
  nextElement: number;
  passwordFields: string[];
}

export interface ElementRef {
  ref: number;
  frame: string | null;
  node: number;
  link: boolean;
}

export type StopCause = "person" | "chrome_bar";

export interface PendingConsent {
  origin: string;
  mode: "first_use" | "ask";
}

interface OfferedTab {
  tabId: number;
  origin: string | null;
}

export interface SessionState {
  id: string;
  projectLabel: string;
  level: Level;
  sites: SitesPolicy;
  sensitivePages: string[] | null;
  showActions: boolean;
  groupId: number | null;
  nextRef: number;
  tabs: SessionTab[];
  offered: OfferedTab[];
  halted: boolean;
  stoppedBy: StopCause | null;
  denied: string[];
  consents: PendingConsent[];
  downloadBlocked: boolean;
  unsettledSites: string[];
  sitesNotAdded: string[];
}

export type PanelRequest =
  | { cmd: "open" }
  | { cmd: "connect" }
  | { cmd: "pair" }
  | { cmd: "add_tab"; tabId: number; projectLabel?: string }
  | { cmd: "remove_tab"; tabId: number }
  | { cmd: "stop" }
  | { cmd: "resume" }
  | { cmd: "end" }
  | { cmd: "consent"; origin: string; allow: boolean };

export type PanelResponse = { ok: true; detail: string } | { ok: false; error: string };

export const SESSION_KEYS = {
  link: "link",
  session: "session",
  pendingTabs: "pending_tabs",
  lostSessions: "lost_sessions",
  reconnectFailures: "reconnect_failures",
  activeProject: "active_project",
  agentNavigations: "agent_navigations",
  downloadWindow: "download_window",
} as const;

export const LOCAL_KEYS = {
  pairingId: "pairing_id",
  installId: "ext_install_id",
  confirmedOrigins: "confirmed_origins",
} as const;
