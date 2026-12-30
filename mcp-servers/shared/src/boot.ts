/**
 * Declarative worker boot, SSOT for every built-in worker's `main()`.
 * @module shared/boot
 */

import { readFileSync } from 'node:fs';
import { createMCPServer, type MCPServerOptions } from './server.js';
import { ts } from './logger.js';
import type { CredentialFields, Credentials } from './credentials.js';
import { createClientGetter, type GetClient } from './client-getter.js';

interface CommonBootOptions {
  serverName: string;
  version: string;
  defaultPort?: string;
  displayName?: string;
  authTokenEnv?: string;
  host?: string;
}

/** Options for a worker whose client reads its credential files on every tool call. */
export interface CredentialsBootOptions<C> extends CommonBootOptions {
  credentials: CredentialFields;
  makeClient: (credentials: Credentials) => C;
  makeTools: (getClient: GetClient<C>) => MCPServerOptions['tools'];
  makeHealthCheck?: (getClient: GetClient<C>) => MCPServerOptions['healthCheck'];
}

/** Options for a worker that needs no credentials. */
export interface CredentialFreeBootOptions extends CommonBootOptions {
  makeTools: () => MCPServerOptions['tools'];
}

interface ServerWiring {
  tools: MCPServerOptions['tools'];
  healthCheck?: MCPServerOptions['healthCheck'];
}

/**
 * Boot a worker from declarative options and return the actual listening port.
 * @param opts - Declarative boot configuration
 */
export async function bootWorker<C>(opts: CredentialsBootOptions<C>): Promise<number>;
export async function bootWorker(opts: CredentialFreeBootOptions): Promise<number>;
export async function bootWorker<C>(
  opts: CredentialsBootOptions<C> | CredentialFreeBootOptions
): Promise<number> {
  const { serverName, version, defaultPort = '3000', authTokenEnv, host } = opts;
  const displayName = opts.displayName ?? serverName;

  console.log(`${ts()} 🚀 Starting ${serverName}...`);

  const port = parseInt(process.env.PORT || defaultPort, 10);
  if (Number.isNaN(port) || port < 0 || port > 65535) {
    console.error(`${ts()} ${serverName} FATAL: invalid PORT value`);
    process.exit(1);
  }

  let authToken: string | undefined;
  if (authTokenEnv) {
    authToken = readAuthToken(authTokenEnv);
    if (!authToken) {
      console.error(
        `${ts()} FATAL: ${authTokenEnv} is required (or a non-empty file named by ${authTokenEnv}_FILE). ` +
          `${serverName} must not run without authentication.`
      );
      process.exit(1);
    }
  }

  const { tools, healthCheck } =
    'credentials' in opts
      ? wireCredentialsWorker(opts, displayName)
      : wireCredentialFreeWorker(opts);

  const server = createMCPServer({
    name: serverName,
    version,
    port,
    ...(host !== undefined ? { host } : {}),
    tools,
    ...(authToken ? { auth: { token: authToken } } : {}),
    ...(healthCheck ? { healthCheck } : {}),
  });

  const actualPort = await server.start();
  process.stdout.write(JSON.stringify({ port: actualPort }) + '\n');
  console.log(`${ts()} ✅ ${serverName} started on port ${actualPort} (auth enforced)`);
  return actualPort;
}

function wireCredentialsWorker<C>(
  opts: CredentialsBootOptions<C>,
  displayName: string
): ServerWiring {
  const getClient = createClientGetter({
    displayName,
    fields: opts.credentials,
    makeClient: opts.makeClient,
  });
  return {
    tools: opts.makeTools(getClient),
    healthCheck: opts.makeHealthCheck
      ? opts.makeHealthCheck(getClient)
      : async () => {
          await getClient();
        },
  };
}

function wireCredentialFreeWorker(opts: CredentialFreeBootOptions): ServerWiring {
  return { tools: opts.makeTools() };
}

function readAuthToken(authTokenEnv: string): string | undefined {
  const fileEnv = `${authTokenEnv}_FILE`;
  const tokenFile = process.env[fileEnv];
  if (tokenFile) {
    try {
      const fromFile = readFileSync(tokenFile, 'utf8').trim();
      if (fromFile) {
        return fromFile;
      }
    } catch {
      console.warn(`${ts()} ${fileEnv} is set but the file it names cannot be read`);
    }
  }
  return process.env[authTokenEnv] || undefined;
}
