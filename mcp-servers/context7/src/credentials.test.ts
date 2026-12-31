import { describe, it, expect, beforeAll, beforeEach, afterEach, vi } from 'vitest';
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { platform, tmpdir } from 'node:os';
import { join } from 'node:path';
import { MockAgent, getGlobalDispatcher, setGlobalDispatcher, type Dispatcher } from 'undici';
import { bootWorker } from '@speedwave/mcp-shared';
import type { ToolDefinition } from '@speedwave/mcp-shared';
import { CONTEXT7_CREDENTIALS, createContext7Client } from './client.js';
import { createToolDefinitions } from './tools/index.js';

describe('Context7 worker credentials', () => {
  let dir: string;
  let savedDispatcher: Dispatcher;
  const savedTokensDir = process.env.TOKENS_DIR;

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), 'context7-credentials-'));
    process.env.TOKENS_DIR = dir;
    savedDispatcher = getGlobalDispatcher();
    const agent = new MockAgent();
    agent.disableNetConnect();
    agent
      .get('https://context7.com')
      .intercept({ path: /^\/api\/v2\/libs\/search/, method: 'GET' })
      .reply(200, (opts) =>
        JSON.stringify({
          results: [{ id: String((opts.headers as Record<string, string>).Authorization) }],
        })
      )
      .persist();
    setGlobalDispatcher(agent);
  });

  afterEach(() => {
    setGlobalDispatcher(savedDispatcher);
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
      serverName: 'mcp-context7-credentials-test',
      version: '0.0.0',
      displayName: 'Context7',
      credentials: CONTEXT7_CREDENTIALS,
      makeClient: createContext7Client,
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

  async function authorizationSent(all: ToolDefinition[]): Promise<string> {
    const handler = all.find((d) => d.tool.name === 'resolveLibraryId')!.handler;
    const result = await handler({ libraryName: 'react', query: 'hooks' }, {} as never);
    return result.isError
      ? `error: ${result.content[0].text}`
      : JSON.parse(result.content[0].text).matches[0].id;
  }

  it('sends an api key changed between two tool calls on the second call', async () => {
    writeFileSync(join(dir, 'api_key'), 'first\n');
    const all = tools();
    const before = await authorizationSent(all);
    writeFileSync(join(dir, 'api_key'), 'second\n');
    const after = await authorizationSent(all);
    expect(before).toBe('Bearer first');
    expect(after).toBe('Bearer second');
  });

  it('sends the api key written to a worker started without it from the next call', async () => {
    const all = tools();
    const before = await authorizationSent(all);
    writeFileSync(join(dir, 'api_key'), 'late');
    const after = await authorizationSent(all);
    expect(before).toBe('undefined');
    expect(after).toBe('Bearer late');
  });

  it('falls back to anonymous requests on the next call after the api key file is removed', async () => {
    writeFileSync(join(dir, 'api_key'), 'gone');
    const all = tools();
    const before = await authorizationSent(all);
    rmSync(join(dir, 'api_key'));
    const after = await authorizationSent(all);
    expect(before).toBe('Bearer gone');
    expect(after).toBe('undefined');
  });

  it.skipIf(platform() === 'win32' || process.getuid?.() === 0)(
    'answers with an error, not anonymously, when the api key file cannot be read',
    async () => {
      writeFileSync(join(dir, 'api_key'), 'secret');
      chmodSync(join(dir, 'api_key'), 0o000);
      const result = await authorizationSent(tools());
      chmodSync(join(dir, 'api_key'), 0o600);
      expect(result).toMatch(/^error: .*api_key/);
    }
  );
});
