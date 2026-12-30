/** Bridge address family. */
export type BrowserBridgeMode = 'ipv6' | 'ipv4_fallback';

/** Pairing window. */
export interface BrowserPairingWindow {
  pending: boolean;
  expires_in_s: number;
  unpacked: boolean;
}

/** A paired browser. */
export interface BrowserPairing {
  pairing_id: string;
  label: string;
  browser: string;
  created: string;
  last_seen: string;
  connected: boolean;
}

/** An open session. */
export interface BrowserSession {
  pairing_id: string;
  project: string;
  tabs: number;
  stopped: boolean;
  acts: boolean;
}

/** Browser integration state. */
export interface BrowserStatus {
  running: boolean;
  enabled: boolean;
  default_project: string | null;
  bridge_mode: BrowserBridgeMode | null;
  pairing: BrowserPairingWindow;
  pairings: BrowserPairing[];
  connected: boolean;
  sessions: BrowserSession[];
}

export const MAX_SITE_RULES = 100;

export const BROWSER_SCREENSHOTS_REQUEST_EVENT = 'browser_screenshots_request';

/** A request from the browser panel to work from screenshots on a site. */
export interface BrowserScreenshotsRequest {
  project: string;
  origin: string;
}

/** What the agent may do in the browser. */
export type BrowserLevel = 'view' | 'browse' | 'act';

/** Which actions ask for consent. */
export type BrowserConsentMode = 'careful' | 'relaxed';

/** How the agent reaches a site that is not on the allowlist. */
export type BrowserSitesMode = 'list' | 'ask';

/** What makes the browser read-only. */
export type BrowserReadOnlyCause = 'organization' | 'project' | 'integration';

/** One allowlist rule. */
export interface BrowserSiteRule {
  site: string;
  build_urls: boolean;
  trusted: boolean;
  work_from_screenshots?: boolean;
}

/** Browser settings of a project. */
export interface BrowserSettings {
  level: BrowserLevel;
  sites: BrowserSitesMode;
  allowlist: BrowserSiteRule[];
  screenshot: boolean;
  consent: BrowserConsentMode;
  sensitive_pages: string[];
  show_actions: boolean;
}

/** What the organization allows at most. */
export interface BrowserOrganizationLimits {
  max_level: BrowserLevel;
  relaxed: boolean;
  trusted_sites: boolean;
  sensitive_pages: string[];
  work_from_screenshots: boolean;
}

/** What the organization keeps the person from turning on. */
export interface BrowserSettingsLocks {
  relaxed: boolean;
  trusted_sites: string[];
  work_from_screenshots: string[];
}

/** An allowlist address stored as its origin. */
export interface BrowserShortenedSite {
  site: string;
  path_dropped: boolean;
}

/** Browser settings with the level that applies. */
export interface BrowserSettingsView {
  settings: BrowserSettings;
  effective_level: BrowserLevel;
  read_only: BrowserReadOnlyCause | null;
  pii_policy_active: boolean;
  organization: BrowserOrganizationLimits;
  locks: BrowserSettingsLocks;
  act_available: boolean;
  shortened_sites: BrowserShortenedSite[];
  screenshot_sites: string[];
}
