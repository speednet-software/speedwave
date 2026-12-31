#!/usr/bin/env node
/**
 * MCP Context7 Worker: wraps the Context7 REST API as an MCP worker, anonymous mode supported.
 * @module mcp-context7
 */

import { bootWorker, ts } from '@speedwave/mcp-shared';
import { CONTEXT7_CREDENTIALS, createContext7Client } from './client.js';
import { createToolDefinitions } from './tools/index.js';

bootWorker({
  serverName: 'mcp-context7',
  version: '0.1.0',
  displayName: 'Context7',
  authTokenEnv: 'MCP_CONTEXT7_AUTH_TOKEN',
  host: '0.0.0.0',
  credentials: CONTEXT7_CREDENTIALS,
  makeClient: createContext7Client,
  makeTools: createToolDefinitions,
}).catch((error) => {
  console.error(`${ts()} Fatal error:`, error);
  process.exit(1);
});
