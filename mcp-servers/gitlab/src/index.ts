/**
 * MCP GitLab Worker: isolated GitLab MCP server with per-service token isolation.
 * @module mcp-gitlab
 */

import { bootWorker, ts } from '@speedwave/mcp-shared';
import { GITLAB_CREDENTIALS, createGitLabClient } from './client.js';
import { createToolDefinitions } from './tools/index.js';

bootWorker({
  serverName: 'mcp-gitlab',
  version: '1.0.0',
  displayName: 'GitLab',
  authTokenEnv: 'MCP_GITLAB_AUTH_TOKEN',
  host: '0.0.0.0',
  credentials: GITLAB_CREDENTIALS,
  makeClient: createGitLabClient,
  makeTools: createToolDefinitions,
}).catch((error) => {
  console.error(`${ts()} Fatal error:`, error);
  process.exit(1);
});
