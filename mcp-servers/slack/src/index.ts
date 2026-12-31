/**
 * MCP Slack Worker with per-service token isolation.
 * @module mcp-slack
 */

import { bootWorker, ts } from '@speedwave/mcp-shared';
import { SLACK_CREDENTIALS, createSlackClients } from './client.js';
import { createToolDefinitions } from './tools/index.js';

bootWorker({
  serverName: 'mcp-slack',
  version: '1.0.0',
  displayName: 'Slack',
  authTokenEnv: 'MCP_SLACK_AUTH_TOKEN',
  host: '0.0.0.0',
  credentials: SLACK_CREDENTIALS,
  makeClient: createSlackClients,
  makeTools: createToolDefinitions,
}).catch((error) => {
  console.error(`${ts()} Fatal error:`, error);
  process.exit(1);
});
