import { describe, it, expect, beforeAll, beforeEach, afterEach, vi } from 'vitest';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { bootWorker, notConfiguredMessage } from '@speedwave/mcp-shared';
import type { ToolDefinition } from '@speedwave/mcp-shared';

vi.mock('@gitbeaker/rest', () => {
  class MockGitlab {
    Users: { showCurrentUser: () => Promise<{ id: number; username: string }> };
    constructor(opts: { token: string; host: string }) {
      this.Users = {
        showCurrentUser: async () => ({ id: 1, username: `${opts.token}@${opts.host}` }),
      };
    }
  }
  return { Gitlab: MockGitlab };
});

const { GITLAB_CREDENTIALS, createGitLabClient } = await import('./client.js');
const { createToolDefinitions } = await import('./tools/index.js');

describe('GitLab worker credentials', () => {
  let dir: string;
  const savedTokensDir = process.env.TOKENS_DIR;
  const savedGitlabUrl = process.env.GITLAB_URL;

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), 'gitlab-credentials-'));
    process.env.TOKENS_DIR = dir;
    delete process.env.GITLAB_URL;
  });

  afterEach(() => {
    rmSync(dir, { recursive: true, force: true });
    restoreEnv('TOKENS_DIR', savedTokensDir);
    restoreEnv('GITLAB_URL', savedGitlabUrl);
  });

  function restoreEnv(name: string, value: string | undefined): void {
    if (value === undefined) {
      delete process.env[name];
    } else {
      process.env[name] = value;
    }
  }

  let booted: ToolDefinition[] = [];

  beforeAll(async () => {
    vi.stubEnv('PORT', '0');
    vi.spyOn(console, 'log').mockImplementation(() => {});
    vi.spyOn(process.stdout, 'write').mockImplementation(() => true);
    await bootWorker({
      serverName: 'mcp-gitlab-credentials-test',
      version: '0.0.0',
      displayName: 'GitLab',
      credentials: GITLAB_CREDENTIALS,
      makeClient: createGitLabClient,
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

  async function currentIdentity(all: ToolDefinition[]): Promise<string> {
    const handler = all.find((d) => d.tool.name === 'getCurrentUser')!.handler;
    const result = await handler({}, {} as never);
    return result.isError
      ? `error: ${result.content[0].text}`
      : JSON.parse(result.content[0].text!).username;
  }

  it('uses a token file changed between two tool calls on the second call', async () => {
    writeFileSync(join(dir, 'token'), 'first\n');
    const all = tools();
    const before = await currentIdentity(all);
    writeFileSync(join(dir, 'token'), 'second\n');
    const after = await currentIdentity(all);
    expect(before).toBe('first@https://gitlab.com');
    expect(after).toBe('second@https://gitlab.com');
  });

  it('uses a host_url file changed between two tool calls on the second call', async () => {
    writeFileSync(join(dir, 'token'), 't');
    writeFileSync(join(dir, 'host_url'), 'https://one.example.com\n');
    const all = tools();
    const before = await currentIdentity(all);
    writeFileSync(join(dir, 'host_url'), 'https://two.example.com\n');
    const after = await currentIdentity(all);
    expect(before).toBe('t@https://one.example.com');
    expect(after).toBe('t@https://two.example.com');
  });

  it('falls back to GITLAB_URL when host_url is absent and to gitlab.com when both are', async () => {
    writeFileSync(join(dir, 'token'), 'one');
    process.env.GITLAB_URL = 'https://env.example.com';
    const fromEnv = await currentIdentity(tools());
    writeFileSync(join(dir, 'token'), 'two');
    delete process.env.GITLAB_URL;
    const fromDefault = await currentIdentity(tools());
    expect(fromEnv).toBe('one@https://env.example.com');
    expect(fromDefault).toBe('two@https://gitlab.com');
  });

  it('falls through to gitlab.com when GITLAB_URL is empty', async () => {
    writeFileSync(join(dir, 'token'), 't');
    process.env.GITLAB_URL = '';
    expect(await currentIdentity(tools())).toBe('t@https://gitlab.com');
  });

  it('works after the token file is written to a worker started without it', async () => {
    const all = tools();
    const before = await currentIdentity(all);
    writeFileSync(join(dir, 'token'), 'late');
    const after = await currentIdentity(all);
    expect(before).toBe(`error: Error: ${notConfiguredMessage('GitLab')}`);
    expect(after).toBe('late@https://gitlab.com');
  });

  it('answers not configured on the next call after the token file is removed', async () => {
    writeFileSync(join(dir, 'token'), 'gone');
    const all = tools();
    const before = await currentIdentity(all);
    rmSync(join(dir, 'token'));
    const after = await currentIdentity(all);
    expect(before).toBe('gone@https://gitlab.com');
    expect(after).toBe(`error: Error: ${notConfiguredMessage('GitLab')}`);
  });
});
