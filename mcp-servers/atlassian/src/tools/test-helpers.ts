import { NotConfiguredError, type GetClient } from '@speedwave/mcp-shared';
import type { AtlassianClient } from '../client.js';

/**
 * A getter that returns the given mock client.
 * @param mock - Mock standing in for the client
 */
export function clientOf(mock: unknown): GetClient<AtlassianClient> {
  return async () => mock as AtlassianClient;
}

/** A getter whose credential files are missing. */
export async function unconfiguredClient(): Promise<AtlassianClient> {
  throw new NotConfiguredError('Atlassian');
}
