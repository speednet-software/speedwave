/**
 * MCP GitHub Worker: isolated GitHub MCP server with per-service token isolation.
 * @module mcp-github
 */

import { bootWorker, ts } from '@speedwave/mcp-shared';
import { GITHUB_CREDENTIALS, createGitHubClient } from './client.js';
import { createToolDefinitions } from './tools/index.js';

bootWorker({
  serverName: 'mcp-github',
  version: '1.0.0',
  displayName: 'GitHub',
  authTokenEnv: 'MCP_GITHUB_AUTH_TOKEN',
  host: '0.0.0.0',
  credentials: GITHUB_CREDENTIALS,
  makeClient: createGitHubClient,
  makeTools: createToolDefinitions,
}).catch((error) => {
  console.error(`${ts()} Fatal error:`, error);
  process.exit(1);
});
