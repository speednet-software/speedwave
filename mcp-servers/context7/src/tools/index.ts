/**
 * Aggregate tool definitions for the Context7 worker.
 * @module mcp-context7/tools
 */

import { ToolDefinition, withDeclaredParams, type GetClient } from '@speedwave/mcp-shared';
import type { Context7Client } from '../client.js';
import { createResolveLibraryIdTool } from './resolve_library_id.js';
import { createQueryDocsTool } from './query_docs.js';

/**
 * Build the full list of Context7 tool definitions.
 * @param getClient - Reads the api key file and returns the current Context7 client
 */
export function createToolDefinitions(getClient: GetClient<Context7Client>): ToolDefinition[] {
  return [createResolveLibraryIdTool(getClient), createQueryDocsTool(getClient)].map(
    ({ tool, handler }) => ({ tool, handler: withDeclaredParams(tool, handler) })
  );
}

export { resolveLibraryIdTool, createResolveLibraryIdTool } from './resolve_library_id.js';
export { queryDocsTool, createQueryDocsTool } from './query_docs.js';
