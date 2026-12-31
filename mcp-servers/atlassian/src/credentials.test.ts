import { describe, it, expect, beforeAll, beforeEach, afterEach, vi } from 'vitest';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { bootWorker, notConfiguredMessage } from '@speedwave/mcp-shared';
import type { ToolDefinition } from '@speedwave/mcp-shared';

const requests = vi.hoisted(() => ({ sent: 0 }));

vi.mock('axios', async () => {
  const actual = await vi.importActual<typeof import('axios')>('axios');
  const create = (config: { baseURL: string; headers: { Authorization: string } }) => ({
    request: async () => {
      requests.sent += 1;
      const login = Buffer.from(config.headers.Authorization.slice('Basic '.length), 'base64');
      return {
        data: {
          accountId: login.toString(),
          displayName: config.baseURL,
          results: [{ key: 'AAA' }, { key: 'BBB' }],
        },
      };
    },
  });
  return { default: { create, isAxiosError: actual.default.isAxiosError } };
});

const { ATLASSIAN_CREDENTIALS } = await import('./auth.js');
const { createAtlassianClient } = await import('./client.js');
const { createToolDefinitions } = await import('./tools/index.js');

describe('Atlassian worker credentials', () => {
  let dir: string;
  const savedTokensDir = process.env.TOKENS_DIR;

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), 'atlassian-credentials-'));
    requests.sent = 0;
    process.env.TOKENS_DIR = dir;
  });

  afterEach(() => {
    rmSync(dir, { recursive: true, force: true });
    if (savedTokensDir === undefined) {
      delete process.env.TOKENS_DIR;
    } else {
      process.env.TOKENS_DIR = savedTokensDir;
    }
  });

  function write(files: Record<string, string>): void {
    for (const [name, content] of Object.entries(files)) {
      writeFileSync(join(dir, name), content);
    }
  }

  let booted: ToolDefinition[] = [];

  beforeAll(async () => {
    vi.stubEnv('PORT', '0');
    vi.spyOn(console, 'log').mockImplementation(() => {});
    vi.spyOn(process.stdout, 'write').mockImplementation(() => true);
    await bootWorker({
      serverName: 'mcp-atlassian-credentials-test',
      version: '0.0.0',
      displayName: 'Atlassian',
      credentials: ATLASSIAN_CREDENTIALS,
      makeClient: createAtlassianClient,
      makeTools: (getClient) => {
        booted = createToolDefinitions(getClient);
        return booted;
      },
    });
    vi.restoreAllMocks();
    vi.unstubAllEnvs();
  });

  function tools(): ToolDefinition[] {
    return booted;
  }

  async function call(all: ToolDefinition[], name: string): Promise<string> {
    const result = await all.find((d) => d.tool.name === name)!.handler({}, {} as never);
    return result.isError ? `error: ${result.content[0].text}` : result.content[0].text;
  }

  const site = { site_url: 'https://acme.atlassian.net', email: 'bot@acme.com' };

  it('uses an api token changed between two tool calls on the second call', async () => {
    write({ ...site, api_token: 'first' });
    const all = tools();
    const before = await call(all, 'getMyself');
    write({ api_token: 'second' });
    const after = await call(all, 'getMyself');
    expect(before).toContain('bot@acme.com:first');
    expect(after).toContain('bot@acme.com:second');
  });

  it('uses a site url changed between two tool calls on the second call', async () => {
    write({ ...site, api_token: 't' });
    const all = tools();
    write({ site_url: 'https://other.atlassian.net' });
    expect(await call(all, 'getMyself')).toContain('https://other.atlassian.net');
  });

  it('applies a changed space key list from the next call', async () => {
    write({ ...site, api_token: 't', confluence_space_keys: 'aaa' });
    const all = tools();
    const before = await call(all, 'listSpaces');
    write({ confluence_space_keys: 'bbb' });
    const after = await call(all, 'listSpaces');
    expect(JSON.parse(before).spaces.map((s: { key: string }) => s.key)).toEqual(['AAA']);
    expect(JSON.parse(after).spaces.map((s: { key: string }) => s.key)).toEqual(['BBB']);
  });

  it('works after the files are written to a worker started without them', async () => {
    const all = tools();
    const before = await call(all, 'getMyself');
    write({ ...site, api_token: 'late' });
    const after = await call(all, 'getMyself');
    expect(before).toBe(`error: Error: ${notConfiguredMessage('Atlassian')}`);
    expect(after).toContain('bot@acme.com:late');
  });

  it('answers not configured on the next call after a required file is removed', async () => {
    write({ ...site, api_token: 'gone' });
    const all = tools();
    const before = await call(all, 'getMyself');
    write({ api_token: '' });
    const after = await call(all, 'getMyself');
    expect(before).toContain('bot@acme.com:gone');
    expect(after).toBe(`error: Error: ${notConfiguredMessage('Atlassian')}`);
  });

  it('fails the call and sends no request when the Jira project key list cannot be read', async () => {
    write({ ...site, api_token: 't' });
    mkdirSync(join(dir, 'jira_project_keys'));
    const result = await call(tools(), 'getMyself');
    expect(result).toMatch(/^error: .*jira_project_keys/);
    expect(requests.sent).toBe(0);
  });

  it('refuses a site url outside atlassian.net on that call', async () => {
    write({ site_url: 'https://acme.example.com', email: 'bot@acme.com', api_token: 't' });
    const after = await call(tools(), 'getMyself');
    expect(after).toMatch(/^error: .*site_url/);
  });
});
