/** Central registry for all Slack tools (domain-tools pattern). */

import { ToolDefinition, withDeclaredParams, type GetClient } from '@speedwave/mcp-shared';
import { SlackClients } from '../client.js';

export { withValidation, ToolResult } from './validation.js';

import { createChannelTools } from './channel-tools.js';
import { createDmTools } from './dm-tools.js';
import { createFileTools } from './file-tools.js';
import { createScheduledTools } from './scheduled-tools.js';
import { createUserTools } from './user-tools.js';

/**
 * Creates complete tool definitions array for Slack MCP server.
 * @param getClient - Returns the Slack client container for one call.
 */
export function createToolDefinitions(getClient: GetClient<SlackClients>): ToolDefinition[] {
  return [
    ...createChannelTools(getClient),
    ...createDmTools(getClient),
    ...createFileTools(getClient),
    ...createScheduledTools(getClient),
    ...createUserTools(getClient),
  ].map(({ tool, handler }) => ({ tool, handler: withDeclaredParams(tool, handler) }));
}
