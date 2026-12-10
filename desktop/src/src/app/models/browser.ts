/** Address family the browser bridge listens on; mirrors `bind_mode_name` in `browser/mod.rs`. */
export type BrowserBridgeMode = 'ipv6' | 'ipv4_fallback';

/** The pairing window Desktop holds open for a browser; mirrors `PairingWindowView`. */
export interface BrowserPairingWindow {
  pending: boolean;
  expires_in_s: number;
}

/** A paired browser; mirrors `PairingView`. */
export interface BrowserPairing {
  pairing_id: string;
  label: string;
  browser: string;
  created: string;
  last_seen: string;
}

/** The open browser session; mirrors `SessionView`. */
export interface BrowserSession {
  project: string;
  tabs: number;
}

/** State of the browser integration; mirrors `BrowserStatus` of the `browser_status` command. */
export interface BrowserStatus {
  running: boolean;
  enabled: boolean;
  bridge_mode: BrowserBridgeMode | null;
  pairing: BrowserPairingWindow;
  pairings: BrowserPairing[];
  connected: boolean;
  session: BrowserSession | null;
}
