/**
 * Tests for Atlassian credential mapping and the auth-token wiring.
 */

import { describe, it, expect, afterEach } from 'vitest';
import http from 'node:http';
import { createMCPServer } from '@speedwave/mcp-shared';
import { atlassianConfig } from './auth.js';

const BASE = {
  site_url: 'https://acme.atlassian.net',
  email: 'bot@acme.com',
  api_token: 'ATATT3xSecret',
};

describe('atlassianConfig', () => {
  it('maps the credential values to the worker configuration', () => {
    expect(atlassianConfig(BASE)).toEqual({
      siteUrl: 'https://acme.atlassian.net',
      email: 'bot@acme.com',
      apiToken: 'ATATT3xSecret',
      jiraProjectKeys: [],
      confluenceSpaceKeys: [],
    });
  });

  it('parses allowlists (comma and whitespace separated, deduped, upper-cased)', () => {
    const cfg = atlassianConfig({
      ...BASE,
      jira_project_keys: 'proj, ops\nproj',
      confluence_space_keys: 'dev docs',
    });
    expect(cfg.jiraProjectKeys).toEqual(['PROJ', 'OPS']);
    expect(cfg.confluenceSpaceKeys).toEqual(['DEV', 'DOCS']);
  });

  it('lower-cases the host and strips a trailing slash', () => {
    expect(atlassianConfig({ ...BASE, site_url: 'https://ACME.Atlassian.Net/' }).siteUrl).toBe(
      'https://acme.atlassian.net'
    );
  });

  it('accepts explicit port 443', () => {
    expect(atlassianConfig({ ...BASE, site_url: 'https://acme.atlassian.net:443' }).siteUrl).toBe(
      'https://acme.atlassian.net'
    );
  });

  it.each([
    ['http (not https)', 'http://acme.atlassian.net'],
    ['wrong domain', 'https://acme.example.com'],
    ['jira-server style host', 'https://jira.acme.com'],
    ['embedded credentials', 'https://user:pass@acme.atlassian.net'],
    ['non-default port', 'https://acme.atlassian.net:8443'],
    ['has a path', 'https://acme.atlassian.net/wiki'],
    ['not a URL at all', 'acme.atlassian.net'],
  ])('rejects %s', (_label, input) => {
    expect(() => atlassianConfig({ ...BASE, site_url: input })).toThrow(/site_url/);
  });
});

describe('atlassian auth enforcement (process exit)', () => {
  it('exits with code 1 when MCP_ATLASSIAN_AUTH_TOKEN is not set', async () => {
    const { execFile } = await import('node:child_process');
    const { promisify } = await import('node:util');
    const exec = promisify(execFile);
    const cwd = new URL('..', import.meta.url).pathname;
    try {
      await exec('node', ['dist/index.js'], {
        cwd,
        env: { ...process.env, MCP_ATLASSIAN_AUTH_TOKEN: '' },
        timeout: 5000,
      });
      expect.unreachable('Should have exited with code 1');
    } catch (error: unknown) {
      const e = error as { code: number; stderr: string };
      expect(e.code).toBe(1);
      expect(e.stderr).toContain('MCP_ATLASSIAN_AUTH_TOKEN is required');
    }
  });
});

describe('atlassian middleware wiring', () => {
  let server: http.Server | undefined;
  let port: number;
  const LOOPBACK = '127.0.0.1';

  function request(opts: {
    path: string;
    method?: string;
    headers?: Record<string, string>;
    body?: string;
  }): Promise<{ status: number; body: string }> {
    return new Promise((resolve, reject) => {
      const timeout = setTimeout(() => {
        reject(new Error('Request timeout'));
        req.destroy();
      }, 5000);
      const req = http.request(
        {
          hostname: LOOPBACK,
          port,
          path: opts.path,
          method: opts.method || 'GET',
          headers: opts.headers || {},
          agent: false,
        },
        (res) => {
          let data = '';
          res.on('data', (c: Buffer) => (data += c));
          res.on('end', () => {
            clearTimeout(timeout);
            resolve({ status: res.statusCode!, body: data });
          });
        }
      );
      req.on('error', (err) => {
        clearTimeout(timeout);
        reject(err);
      });
      if (opts.body) req.write(opts.body);
      req.end();
    });
  }

  afterEach(async () => {
    if (server) {
      await new Promise<void>((resolve) => server!.close(() => resolve()));
      server = undefined;
    }
  });

  async function listen(mcp: ReturnType<typeof createMCPServer>): Promise<void> {
    await new Promise<void>((resolve, reject) => {
      server = mcp.app.listen(0, LOOPBACK, () => {
        const addr = server!.address();
        if (!addr || typeof addr !== 'object' || addr.address !== LOOPBACK) {
          reject(new Error(`test server bound to ${JSON.stringify(addr)}, not ${LOOPBACK}`));
          return;
        }
        port = addr.port;
        resolve();
      });
      server.on('error', reject);
    });
  }

  it('returns 401 for requests without a Bearer token', async () => {
    const mcp = createMCPServer({
      name: 'mcp-atlassian-test',
      version: '1.0.0',
      port: 0,
      auth: { token: 'test-atlassian-token' },
    });
    await listen(mcp);
    const res = await request({
      path: '/',
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ jsonrpc: '2.0', method: 'tools/list', id: 1 }),
    });
    expect(res.status).toBe(401);
  });

  it('/health returns 500 when the configured healthCheck throws', async () => {
    const mcp = createMCPServer({
      name: 'mcp-atlassian-test',
      version: '1.0.0',
      port: 0,
      auth: { token: 'test-atlassian-token' },
      healthCheck: async () => {
        throw new Error('Atlassian client not configured');
      },
    });
    await listen(mcp);
    const res = await request({ path: '/health' });
    expect(res.status).toBe(500);
    expect(JSON.parse(res.body)).toEqual({ status: 'error' });
  });
});
