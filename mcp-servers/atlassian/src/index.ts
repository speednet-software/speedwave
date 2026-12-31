/**
 * MCP Atlassian Worker — isolated Jira & Confluence (Atlassian Cloud) server with per-service token isolation.
 * @module mcp-atlassian
 */

import { bootWorker, ts } from '@speedwave/mcp-shared';
import { ATLASSIAN_CREDENTIALS } from './auth.js';
import { createAtlassianClient } from './client.js';
import { createToolDefinitions } from './tools/index.js';

bootWorker({
  serverName: 'mcp-atlassian',
  version: '1.0.0',
  displayName: 'Atlassian',
  authTokenEnv: 'MCP_ATLASSIAN_AUTH_TOKEN',
  host: '0.0.0.0',
  credentials: ATLASSIAN_CREDENTIALS,
  makeClient: createAtlassianClient,
  makeTools: createToolDefinitions,
}).catch((error) => {
  console.error(`${ts()} Fatal error:`, error);
  process.exit(1);
});
