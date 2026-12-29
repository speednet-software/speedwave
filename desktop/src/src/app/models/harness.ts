/** What a harness declares in its manifest. */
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

/** Display name and capabilities of the harness. */
export interface HarnessInfo {
  name: string;
  capabilities: HarnessCapabilities;
}

export const UNKNOWN_HARNESS_NAME = 'the agent';
