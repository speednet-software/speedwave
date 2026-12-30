/** What a harness declares in its manifest. */
export interface HarnessCapabilities {
  control_channel: boolean;
  plan_limits: boolean;
}

/** Display name and capabilities of the harness. */
export interface HarnessInfo {
  name: string;
  capabilities: HarnessCapabilities;
}

export const UNKNOWN_HARNESS_NAME = 'the agent';
