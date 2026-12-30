/**
 * Declarative worker boot — SSOT for every built-in worker's `main()`.
 * @module shared/boot
 */

import { readFileSync } from 'node:fs';
import { createMCPServer, type MCPServerOptions } from './server.js';
import { ts } from './logger.js';
import { notConfiguredMessage } from './errors.js';
import { retryAsync } from './retry.js';
import type { CredentialFields, Credentials } from './credentials.js';
import { createClientGetter, type GetClient } from './client-getter.js';

/** What to do when the client is absent / not configured. */
export type NotConfiguredPolicy = 'warn' | 'fail';

interface CommonBootOptions {
  /** Server name (e.g. `mcp-github`). */
  serverName: string;
  /** Server version string. */
  version: string;
  /** Default port when `PORT` is unset (default `'3000'`; os/host-side use `'0'`). */
  defaultPort?: string;
  /** Display name for "not configured" messages (e.g. `GitHub`). Defaults to `serverName`. */
  displayName?: string;
  authTokenEnv?: string;
  /** Bind host. Containers pass `'0.0.0.0'`; host-side workers omit it. */
  host?: string;
}

/** Options for a worker whose client reads its credential files on every tool call. */
export interface CredentialsBootOptions<C> extends CommonBootOptions {
  credentials: CredentialFields;
  makeClient: (credentials: Credentials) => C;
  makeTools: (getClient: GetClient<C>) => MCPServerOptions['tools'];
  makeHealthCheck?: (getClient: GetClient<C>) => MCPServerOptions['healthCheck'];
}

/** Options for a worker whose client is built once at start (or that has none). */
export interface ClientBootOptions<C> extends CommonBootOptions {
  /** Initialize the service client. Omit for credential-free workers (office). */
  initClient?: () => Promise<C | null>;
  /** Retry config for `initClient` (default 3 retries, 2 s base). */
  retry?: { maxRetries: number; baseDelayMs: number };
  /** Whether a (possibly non-null) client counts as configured. Default: `client != null`. */
  isConfigured?: (client: C | null) => boolean;
  /** Behaviour when not configured: warn-and-continue or fail-fast. Default `'warn'`. */
  onNotConfigured?: NotConfiguredPolicy;
  /** Build the tool definitions from the (possibly null) client. */
  makeTools: (client: C | null) => MCPServerOptions['tools'];
  /** Build the health check from the (possibly null) client. Omit for none. */
  makeHealthCheck?: (client: C | null, configured: boolean) => MCPServerOptions['healthCheck'];
}

/** Options for {@link bootWorker}. */
export type BootWorkerOptions<C> = CredentialsBootOptions<C> | ClientBootOptions<C>;

interface ServerWiring {
  tools: MCPServerOptions['tools'];
  healthCheck?: MCPServerOptions['healthCheck'];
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

/**
 * Boot a worker from declarative options and return the actual listening port.
 * @param opts - Declarative boot configuration
 */
export async function bootWorker<C>(opts: CredentialsBootOptions<C>): Promise<number>;
export async function bootWorker<C>(opts: ClientBootOptions<C>): Promise<number>;
export async function bootWorker<C>(opts: BootWorkerOptions<C>): Promise<number> {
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
      : await wireClientWorker(opts, displayName);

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

async function wireClientWorker<C>(
  opts: ClientBootOptions<C>,
  displayName: string
): Promise<ServerWiring> {
  const {
    initClient,
    retry = { maxRetries: 3, baseDelayMs: 2000 },
    isConfigured = (c: C | null) => c != null,
    onNotConfigured = 'warn',
  } = opts;

  let client: C | null = null;
  if (initClient) {
    client = await retryAsync(initClient, {
      maxRetries: retry.maxRetries,
      baseDelayMs: retry.baseDelayMs,
      label: `${displayName} client init`,
    });
  }

  const configured = initClient ? isConfigured(client) : true;
  if (initClient && !configured) {
    if (onNotConfigured === 'fail') {
      console.error(`${ts()} ❌ ${notConfiguredMessage(displayName)}`);
      process.exit(1);
    }
    console.warn(`${ts()} ⚠️  ${notConfiguredMessage(displayName)}`);
    console.warn(`${ts()}    Server will start but tools will return errors until configured.`);
  } else if (initClient) {
    console.log(`${ts()} ✅ ${displayName} client initialized`);
  }

  return {
    tools: opts.makeTools(client),
    ...(opts.makeHealthCheck ? { healthCheck: opts.makeHealthCheck(client, configured) } : {}),
  };
}
