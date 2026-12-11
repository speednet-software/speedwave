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
  groupId: number | null;
  nextRef: number;
  tabs: SessionTab[];
  offered: OfferedTab[];
  halted: boolean;
}

export type PanelRequest =
  | { cmd: "open" }
  | { cmd: "connect" }
  | { cmd: "pair" }
  | { cmd: "add_tab"; tabId: number; projectLabel?: string }
  | { cmd: "stop" }
  | { cmd: "resume" }
  | { cmd: "end" };

export type PanelResponse = { ok: true; detail: string } | { ok: false; error: string };

export const SESSION_KEYS = {
  link: "link",
  session: "session",
  pendingTabs: "pending_tabs",
  lostSessions: "lost_sessions",
  reconnectFailures: "reconnect_failures",
  activeProject: "active_project",
} as const;

export const LOCAL_KEYS = {
  pairingId: "pairing_id",
  installId: "ext_install_id",
} as const;
