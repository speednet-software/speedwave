/**
 * MCP SharePoint Worker: isolated SharePoint/Graph API MCP server with per-service token isolation.
 * @module mcp-sharepoint
 */

import { bootWorker, ts } from '@speedwave/mcp-shared';
import { SHAREPOINT_CREDENTIALS, createSharePointClient } from './client.js';
import { createToolDefinitions } from './tools/index.js';

bootWorker({
  serverName: 'mcp-sharepoint',
  version: '1.0.0',
  displayName: 'SharePoint',
  authTokenEnv: 'MCP_SHAREPOINT_AUTH_TOKEN',
  host: '0.0.0.0',
  credentials: SHAREPOINT_CREDENTIALS,
  makeClient: createSharePointClient,
  makeTools: createToolDefinitions,
  makeHealthCheck: (getClient) => async () => {
    const health = (await getClient()).getHealthStatus();
    if (health.tokenSaveError) {
      throw new Error('Token refresh failed');
    }
    if (health.connection === 'failed') {
      throw new Error(`SharePoint siteId resolve failed: ${health.connectionError ?? 'unknown'}`);
    }
  },
}).catch((error) => {
  console.error(`${ts()} Fatal error:`, error);
  process.exit(1);
});
