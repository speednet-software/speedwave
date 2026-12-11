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
}

/** The open session. */
export interface BrowserSession {
  project: string;
  tabs: number;
}

/** Browser integration state. */
export interface BrowserStatus {
  running: boolean;
  enabled: boolean;
  bridge_mode: BrowserBridgeMode | null;
  pairing: BrowserPairingWindow;
  pairings: BrowserPairing[];
  connected: boolean;
  session: BrowserSession | null;
}
