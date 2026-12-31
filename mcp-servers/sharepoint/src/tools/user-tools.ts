/**
 * User Tools - Tools for SharePoint user operations
 */

import {
  Tool,
  ToolDefinition,
  READ_ONLY_ANNOTATIONS,
  META_KEYS,
  type GetClient,
} from '@speedwave/mcp-shared';
import { withValidation, withClient, ToolResult } from './validation.js';
import { SharePointClient } from '../client.js';

const getCurrentUserTool: Tool = {
  name: 'getCurrentUser',
  description:
    'Get the identity (id, displayName, email, userPrincipalName) of the currently authenticated SharePoint user. Call this first whenever a request refers to "my" files, "items I created", or "assigned to me" before filtering listItems/getItem results by author.',
  inputSchema: {
    type: 'object',
    properties: {},
  },
  annotations: READ_ONLY_ANNOTATIONS,
  _meta: { [META_KEYS.DEFER_LOADING]: true },
  keywords: ['sharepoint', 'user', 'current', 'me', 'auth'],
  example: 'const user = await sharepoint.getCurrentUser()',
  outputSchema: {
    type: 'object',
    properties: {
      success: { type: 'boolean' },
      user: {
        type: 'object',
        properties: {
          id: { type: 'string' },
          displayName: { type: 'string' },
          email: { type: 'string' },
          userPrincipalName: { type: 'string' },
        },
      },
      error: { type: 'string' },
    },
    required: ['success'],
  },
  inputExamples: [
    {
      description: 'Get current user (no params)',
      input: {},
    },
  ],
};

/**
 * Get current SharePoint user info
 * @param client - SharePoint client instance
 */
export async function handleGetCurrentUser(client: SharePointClient): Promise<ToolResult> {
  try {
    const result = await client.getCurrentUser();
    return { success: true, data: result };
  } catch (error) {
    return {
      success: false,
      error: { code: 'USER_FAILED', message: SharePointClient.formatError(error) },
    };
  }
}

/**
 * Create user-related tool definitions
 * @param getClient - Returns the SharePoint client for one call
 */
export function createUserTools(getClient: GetClient<SharePointClient>): ToolDefinition[] {
  const gate = withClient(getClient);

  return [
    {
      tool: getCurrentUserTool,
      handler: withValidation<Record<string, unknown>>(gate(handleGetCurrentUser)),
    },
  ];
}
