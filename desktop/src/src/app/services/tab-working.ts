import type { AgentView } from '../chat/agents/agents';

/**
 * Whether a tab has work in progress.
 * @param isStreaming - Whether a response is in progress, also while it waits for an answer.
 * @param agents - The tab's agents.
 * @returns True while a response is in progress or an agent runs.
 */
export function isTabWorking(isStreaming: boolean, agents: readonly AgentView[]): boolean {
  return isStreaming || agents.some((agent) => agent.status === 'running');
}
