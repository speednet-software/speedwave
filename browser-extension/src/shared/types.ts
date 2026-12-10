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
}

export interface SessionState {
  id: string;
  projectLabel: string;
  level: "view";
  groupId: number | null;
  nextRef: number;
  tabs: SessionTab[];
}

export type PanelRequest = { cmd: "connect" } | { cmd: "pair" } | { cmd: "add_tab"; tabId: number };

export type PanelResponse = { ok: true; detail: string } | { ok: false; error: string };

export const SESSION_KEYS = {
  link: "link",
  session: "session",
  pendingTabs: "pending_tabs",
  lostSessions: "lost_sessions",
} as const;

export const LOCAL_KEYS = {
  pairingId: "pairing_id",
  installId: "ext_install_id",
} as const;
