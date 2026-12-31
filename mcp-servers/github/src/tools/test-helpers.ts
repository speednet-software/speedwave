import { NotConfiguredError, type GetClient } from '@speedwave/mcp-shared';
import type { GitHubClient } from '../client.js';

/**
 * A getter that returns the given mock client.
 * @param mock - Mock standing in for the client
 */
export function clientOf(mock: unknown): GetClient<GitHubClient> {
  return async () => mock as GitHubClient;
}

/** A getter whose token file is missing. */
export async function unconfiguredClient(): Promise<GitHubClient> {
  throw new NotConfiguredError('GitHub');
}
