import { NotConfiguredError, type GetClient } from '@speedwave/mcp-shared';
import type { SharePointClient } from '../client.js';

/**
 * A getter that returns the given client.
 * @param client - Client standing in for the real one
 */
export function clientOf(client: SharePointClient): GetClient<SharePointClient> {
  return async () => client;
}

/** A getter whose credential files are missing. */
export async function unconfiguredClient(): Promise<SharePointClient> {
  throw new NotConfiguredError('SharePoint');
}
