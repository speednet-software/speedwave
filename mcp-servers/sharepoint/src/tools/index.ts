/**
 * SharePoint Tools Index
 *
 * Central registry for all SharePoint tools following the domain-tools pattern.
 */

import { ToolDefinition, withDeclaredParams, type GetClient } from '@speedwave/mcp-shared';
import { SharePointClient } from '../client.js';

export { withValidation, validateGraphId, ToolResult } from './validation.js';

import { createFileTools } from './file-tools.js';
import { createUserTools } from './user-tools.js';
import { createPageTools } from './page-tools.js';
import { createListTools } from './list-tools.js';

/**
 * Creates complete tool definitions array for SharePoint MCP server.
 * @param getClient - Returns the SharePoint client for one call
 */
export function createToolDefinitions(getClient: GetClient<SharePointClient>): ToolDefinition[] {
  return [
    ...createFileTools(getClient),
    ...createUserTools(getClient),
    ...createPageTools(getClient),
    ...createListTools(getClient),
  ].map(({ tool, handler }) => ({ tool, handler: withDeclaredParams(tool, handler) }));
}
