import { describe, it, expect, beforeAll, beforeEach, afterEach, vi } from 'vitest';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { bootWorker, notConfiguredMessage } from '@speedwave/mcp-shared';
import type { ToolDefinition } from '@speedwave/mcp-shared';

vi.mock('@slack/web-api', () => {
  class MockWebClient {
    constructor(readonly token: string) {}
    auth = {
      test: async () => ({ ok: true, user_id: `U-${this.token}`, user: `user-of-${this.token}` }),
    };
    users = { info: async () => ({ user: undefined }) };
  }
  return { WebClient: MockWebClient };
});

const { SLACK_CREDENTIALS, createSlackClients } = await import('./client.js');
const { createToolDefinitions } = await import('./tools/index.js');

describe('Slack worker credentials', () => {
  let dir: string;
  const savedTokensDir = process.env.TOKENS_DIR;

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), 'slack-credentials-'));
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
      serverName: 'mcp-slack-credentials-test',
      version: '0.0.0',
      displayName: 'Slack',
      credentials: SLACK_CREDENTIALS,
      makeClient: createSlackClients,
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

  async function currentUserName(all: ToolDefinition[]): Promise<string> {
    const handler = all.find((d) => d.tool.name === 'getCurrentUser')!.handler;
    const result = await handler({}, {} as never);
    const body = JSON.parse(result.content[0].text as string);
    return result.isError ? `${body.code}: ${body.message}` : body.name;
  }

  it('uses an access token changed between two tool calls on the second call', async () => {
    writeFileSync(join(dir, 'access_token'), 'first\n');
    const all = tools();
    const before = await currentUserName(all);
    writeFileSync(join(dir, 'access_token'), 'second\n');
    const after = await currentUserName(all);
    expect(before).toBe('user-of-first');
    expect(after).toBe('user-of-second');
  });

  it('works after the access token is written to a worker started without it', async () => {
    const all = tools();
    const before = await currentUserName(all);
    writeFileSync(join(dir, 'access_token'), 'late');
    const after = await currentUserName(all);
    expect(before).toBe(`NOT_CONFIGURED: ${notConfiguredMessage('Slack')}`);
    expect(after).toBe('user-of-late');
  });

  it('answers not configured on the next call after the access token is removed', async () => {
    writeFileSync(join(dir, 'access_token'), 'gone');
    const all = tools();
    const before = await currentUserName(all);
    rmSync(join(dir, 'access_token'));
    const after = await currentUserName(all);
    expect(before).toBe('user-of-gone');
    expect(after).toBe(`NOT_CONFIGURED: ${notConfiguredMessage('Slack')}`);
  });

  it('reports an unreadable access token file by name', async () => {
    mkdirSync(join(dir, 'access_token'));
    expect(await currentUserName(tools())).toBe(
      "HANDLER_ERROR: Cannot read the credential file 'access_token'"
    );
  });
});
