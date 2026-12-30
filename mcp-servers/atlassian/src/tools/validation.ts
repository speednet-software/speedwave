/**
 * Tool-handler wrapper for the Atlassian worker.
 * @module mcp-atlassian/tools/validation
 */

import {
  withClientGetter,
  type GetClient,
  type ToolsCallResult,
  jsonResult,
  type textResult,
} from '@speedwave/mcp-shared';
import { AtlassianClient } from '../client.js';
import type { StorageBodyInput } from '../adf.js';

/**
 * Build the handler wrapper of one domain client.
 * @param getClient - Reads the credential files and returns the current Atlassian client.
 * @param makeDomain - Builds the domain client from the Atlassian client.
 * @returns A function that wraps a handler for a tool definition.
 */
export function withDomain<D>(
  getClient: GetClient<AtlassianClient>,
  makeDomain: (client: AtlassianClient) => D
) {
  return <T>(
    handler: (
      domain: D,
      params: T
    ) => Promise<ReturnType<typeof jsonResult> | ReturnType<typeof textResult>>
  ): ((params: T) => Promise<ToolsCallResult>) =>
    withClientGetter(getClient, (client, params: T) => handler(makeDomain(client), params), {
      formatError: (error) => AtlassianClient.formatError(error),
    });
}

/**
 * Build the result of a list tool: the items under `key` plus how many were returned.
 * @param key - The result key that holds the items.
 * @param items - The returned items.
 * @returns The JSON tool result `{ <key>: [...], count }`.
 */
export function listResult(key: string, items: unknown[]): ReturnType<typeof jsonResult> {
  return jsonResult({ [key]: items, count: items.length });
}

/**
 * Map a Confluence body tool input to {@link StorageBodyInput}: `bodyStorage` (raw XHTML) takes precedence over `bodyText`.
 * @param p - The tool input fragment.
 * @param p.bodyStorage - Body as raw storage-representation XHTML (takes precedence).
 * @param p.bodyText - Body as plain text (used when `bodyStorage` is absent).
 * @returns The domain-shaped body input.
 */
export function toStorageBodyInput(p: {
  bodyStorage?: string;
  bodyText?: string;
}): StorageBodyInput {
  if (p.bodyStorage !== undefined) return { storage: p.bodyStorage };
  return { text: p.bodyText ?? '' };
}
