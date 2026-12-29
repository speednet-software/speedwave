/** What a harness declares in its manifest. Mirror of Rust `HarnessCapabilities`. */
export interface HarnessCapabilities {
  control_channel: boolean;
  resume_from_message: boolean;
  subagents: boolean;
  workflow: boolean;
  user_questions: boolean;
  plan_limits: boolean;
  ide: boolean;
  statusline: boolean;
  slash_commands: boolean;
}

/** Display name and capabilities of the harness. Mirror of the `get_harness_info` result. */
export interface HarnessInfo {
  name: string;
  capabilities: HarnessCapabilities;
}

/** Name used in texts until the backend has answered. */
export const UNKNOWN_HARNESS_NAME = 'the agent';
