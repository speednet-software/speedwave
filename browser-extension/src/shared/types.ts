import type { ActionArgs, ActionKind, ConsentAnswer, ConsentMode, ErrorCode, Level, SitesPolicy, UserStep } from "../sw/protocol.ts";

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
  expiresAt: number | null;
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

export type StopCause = "person" | "chrome_bar" | "desktop";

export interface PendingConsent {
  origin: string;
  address: string | null;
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
  consent: ConsentMode;
  sensitivePages: string[] | null;
  showActions: boolean;
  screenshotSites: string[];
  groupId: number | null;
  nextRef: number;
  tabs: SessionTab[];
  offered: OfferedTab[];
  halted: boolean;
  stoppedBy: StopCause | null;
  denied: string[];
  consents: PendingConsent[];
  allowedAddresses: string[];
  downloadBlocked: boolean;
  unsettledSites: string[];
  sitesNotAdded: string[];
}

export interface FieldLength {
  name: string;
  length: number;
}

export interface ActionView {
  action: ActionArgs;
  kind: ActionKind;
  name: string;
  topOrigin: string;
  frameOrigin: string;
  destinationOrigin: string | null;
  address: string | null;
  pageTitle: string;
  row: string;
  fields: FieldLength[];
}

export interface ShownCrop {
  image: string;
  width: number;
  height: number;
  dot: { x: number; y: number };
}

export type PointCrop = ShownCrop | { error: ErrorCode };

export interface ActionRequest {
  consentId: string;
  session: string;
  prepareId: string;
  tab: string;
  digest: string;
  taskAllowed: boolean;
  view: ActionView;
  crop: PointCrop | null;
}

export interface UserStepNote {
  session: string;
  tab: string;
  step: UserStep;
  origin: string;
}

export type HistoryOutcome = "done" | "denied" | "user_step" | ErrorCode;

export interface HistoryEntry {
  session: string;
  text: string;
  outcome: HistoryOutcome;
  count: number;
  at: number;
  origin: string;
}

export interface ScreenshotOffer {
  session: string;
  tab: string;
  origin: string;
  tabOrigin: string;
}

export interface ActState {
  requests: ActionRequest[];
  steps: UserStepNote[];
  now: { session: string; view: ActionView } | null;
  history: HistoryEntry[];
  offers: ScreenshotOffer[];
}

export type PanelRequest =
  | { cmd: "open" }
  | { cmd: "connect" }
  | { cmd: "pair" }
  | { cmd: "cancel_pairing" }
  | { cmd: "add_tab"; tabId: number; projectLabel?: string }
  | { cmd: "remove_tab"; tabId: number }
  | { cmd: "stop" }
  | { cmd: "resume" }
  | { cmd: "end" }
  | { cmd: "consent"; origin: string; address: string | null; allow: boolean }
  | { cmd: "answer"; consentId: string; digest: string; answer: ConsentAnswer }
  | { cmd: "screenshots"; origin: string; setUp: boolean };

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
  act: "act",
} as const;

export const LOCAL_KEYS = {
  pairingId: "pairing_id",
  installId: "ext_install_id",
  confirmedOrigins: "confirmed_origins",
} as const;
