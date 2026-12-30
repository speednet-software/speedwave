import { NotConfiguredError, type GetClient } from '@speedwave/mcp-shared';
import type { SlackClients } from '../client.js';

/**
 * A getter that returns the given clients.
 * @param clients - Clients standing in for the real container
 */
export function clientOf(clients: SlackClients): GetClient<SlackClients> {
  return async () => clients;
}

/** A getter whose access token file is missing. */
export async function unconfiguredClient(): Promise<SlackClients> {
  throw new NotConfiguredError('Slack');
}
