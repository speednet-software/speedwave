/** Isolated Redmine MCP server, per-service token isolation, 24 tools across issue/time entry/journal/user/project/relation/config. */

import { bootWorker, ts } from '@speedwave/mcp-shared';
import { REDMINE_CREDENTIALS, createRedmineClient } from './client.js';
import { createToolDefinitions } from './tools/index.js';

bootWorker({
  serverName: 'mcp-redmine',
  version: '1.0.0',
  displayName: 'Redmine',
  authTokenEnv: 'MCP_REDMINE_AUTH_TOKEN',
  host: '0.0.0.0',
  credentials: REDMINE_CREDENTIALS,
  makeClient: createRedmineClient,
  makeTools: createToolDefinitions,
}).catch((error) => {
  console.error(`${ts()} Fatal error:`, error);
  process.exit(1);
});
