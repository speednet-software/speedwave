/**
 * Reads the bearer of a worker from /secrets/<service>-auth-token, in the hub's tmpfs slot
 * `mcp-hub/secrets`. The runtime rewrites that slot while the hub runs, so the file is read on
 * every call and a changed value reaches the next request.
 * Used by http-bridge.ts and tool-discovery.ts for Authorization headers on workers requiring auth.
 */

import { readFileSync } from 'fs';
import { getAllServiceNames } from './service-list.js';
import { ts } from '@speedwave/mcp-shared';

/**
 * Get the bearer for a service from its file; returns undefined if there is none.
 * @param service - Service name.
 */
export function getAuthToken(service: string): string | undefined {
  if (!getAllServiceNames().includes(service)) return undefined;
  try {
    return readFileSync(`/secrets/${service}-auth-token`, 'utf8').trim() || undefined;
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code !== 'ENOENT') {
      console.warn(`${ts()} [auth-tokens] Could not read token for ${service}: ${err}`);
    }
    return undefined;
  }
}
