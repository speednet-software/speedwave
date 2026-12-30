import { describe, it, expect, beforeAll, beforeEach, afterEach, vi } from 'vitest';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { bootWorker, notConfiguredMessage } from '@speedwave/mcp-shared';
import type { ToolDefinition } from '@speedwave/mcp-shared';

vi.mock('@octokit/rest', () => {
  class MockOctokit {
    rest: { users: { getAuthenticated: () => Promise<{ data: { login: string } }> } };
    constructor(opts: { auth: string }) {
      this.rest = {
        users: { getAuthenticated: async () => ({ data: { login: `user-of-${opts.auth}` } }) },
      };
    }
    static plugin() {
      return MockOctokit;
    }
  }
  return { Octokit: MockOctokit };
});
vi.mock('@octokit/plugin-throttling', () => ({ throttling: {} }));
vi.mock('@octokit/plugin-retry', () => ({ retry: {} }));

const { GITHUB_CREDENTIALS, createGitHubClient } = await import('./client.js');
const { createToolDefinitions } = await import('./tools/index.js');

describe('GitHub worker credentials', () => {
  let dir: string;
  const savedTokensDir = process.env.TOKENS_DIR;

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), 'github-credentials-'));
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

  let booted: ToolDefinition[] = [];

  beforeAll(async () => {
    vi.stubEnv('PORT', '0');
    vi.spyOn(console, 'log').mockImplementation(() => {});
    vi.spyOn(process.stdout, 'write').mockImplementation(() => true);
    await bootWorker({
      serverName: 'mcp-github-credentials-test',
      version: '0.0.0',
      displayName: 'GitHub',
      credentials: GITHUB_CREDENTIALS,
      makeClient: createGitHubClient,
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

  async function currentLogin(all: ToolDefinition[]): Promise<string> {
    const handler = all.find((d) => d.tool.name === 'getCurrentUser')!.handler;
    const result = await handler({}, {} as never);
    return result.isError
      ? `error: ${result.content[0].text}`
      : JSON.parse(result.content[0].text).login;
  }

  it('uses a token file changed between two tool calls on the second call', async () => {
    writeFileSync(join(dir, 'token'), 'first\n');
    const all = tools();
    const before = await currentLogin(all);
    writeFileSync(join(dir, 'token'), 'second\n');
    const after = await currentLogin(all);
    expect(before).toBe('user-of-first');
    expect(after).toBe('user-of-second');
  });

  it('works after the token file is written to a worker started without it', async () => {
    const all = tools();
    const before = await currentLogin(all);
    writeFileSync(join(dir, 'token'), 'late');
    const after = await currentLogin(all);
    expect(before).toBe(`error: Error: ${notConfiguredMessage('GitHub')}`);
    expect(after).toBe('user-of-late');
  });

  it('answers not configured on the next call after the token file is removed', async () => {
    writeFileSync(join(dir, 'token'), 'gone');
    const all = tools();
    const before = await currentLogin(all);
    rmSync(join(dir, 'token'));
    const after = await currentLogin(all);
    expect(before).toBe('user-of-gone');
    expect(after).toBe(`error: Error: ${notConfiguredMessage('GitHub')}`);
  });
});
