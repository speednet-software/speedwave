import { describe, it, expect, beforeAll, beforeEach, afterEach, vi } from 'vitest';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { bootWorker, notConfiguredMessage, withSetupGuidance } from '@speedwave/mcp-shared';
import type { ToolDefinition } from '@speedwave/mcp-shared';

vi.mock('axios', async (importOriginal) => {
  const actual = await importOriginal<typeof import('axios')>();
  const create = (opts: { baseURL: string; headers: Record<string, string> }) => ({
    interceptors: { response: { use: () => {} } },
    get: async () => ({
      data: { user: { id: 1, login: opts.headers['X-Redmine-API-Key'], firstname: opts.baseURL } },
    }),
  });
  return { ...actual, default: { ...actual.default, create } };
});

const { REDMINE_CREDENTIALS, createRedmineClient } = await import('./client.js');
const { createToolDefinitions } = await import('./tools/index.js');

describe('Redmine worker credentials', () => {
  let dir: string;
  const savedTokensDir = process.env.TOKENS_DIR;

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), 'redmine-credentials-'));
    process.env.TOKENS_DIR = dir;
    vi.stubEnv('REDMINE_URL', '');
  });

  afterEach(() => {
    vi.unstubAllEnvs();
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
      serverName: 'mcp-redmine-credentials-test',
      version: '0.0.0',
      displayName: 'Redmine',
      credentials: REDMINE_CREDENTIALS,
      makeClient: createRedmineClient,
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

  function writeConfig(hostUrl: string): void {
    writeFileSync(join(dir, 'config.json'), JSON.stringify({ host_url: hostUrl }));
  }

  async function whoAmI(all: ToolDefinition[]): Promise<string> {
    const handler = all.find((d) => d.tool.name === 'getCurrentUser')!.handler;
    const result = await handler({}, {} as never);
    const text = result.content[0].text!;
    return result.isError
      ? `error: ${text}`
      : `${JSON.parse(text).login}@${JSON.parse(text).firstname}`;
  }

  it('uses an api_key file changed between two tool calls on the second call', async () => {
    writeFileSync(join(dir, 'api_key'), 'first\n');
    writeConfig('https://redmine.example.com');
    const all = tools();
    const before = await whoAmI(all);
    writeFileSync(join(dir, 'api_key'), 'second\n');
    const after = await whoAmI(all);
    expect(before).toBe('first@https://redmine.example.com');
    expect(after).toBe('second@https://redmine.example.com');
  });

  it('uses a config.json host_url changed between two tool calls on the second call', async () => {
    writeFileSync(join(dir, 'api_key'), 'key');
    writeConfig('https://one.example.com');
    const all = tools();
    const before = await whoAmI(all);
    writeConfig('https://two.example.com');
    const after = await whoAmI(all);
    expect(before).toBe('key@https://one.example.com');
    expect(after).toBe('key@https://two.example.com');
  });

  it('works after the files are written to a worker started without them', async () => {
    const all = tools();
    const before = await whoAmI(all);
    writeFileSync(join(dir, 'api_key'), 'late');
    writeConfig('https://redmine.example.com');
    const after = await whoAmI(all);
    expect(before).toBe(`error: Error: ${notConfiguredMessage('Redmine')}`);
    expect(after).toBe('late@https://redmine.example.com');
  });

  it('answers not configured on the next call after the api_key file is removed', async () => {
    writeFileSync(join(dir, 'api_key'), 'gone');
    writeConfig('https://redmine.example.com');
    const all = tools();
    const before = await whoAmI(all);
    rmSync(join(dir, 'api_key'));
    const after = await whoAmI(all);
    expect(before).toBe('gone@https://redmine.example.com');
    expect(after).toBe(`error: Error: ${notConfiguredMessage('Redmine')}`);
  });

  it('answers not configured on the next call after config.json is removed and no REDMINE_URL is set', async () => {
    writeFileSync(join(dir, 'api_key'), 'key');
    writeConfig('https://redmine.example.com');
    const all = tools();
    await whoAmI(all);
    rmSync(join(dir, 'config.json'));
    const after = await whoAmI(all);
    expect(after).toBe(`error: Error: ${notConfiguredMessage('Redmine')}`);
  });

  it('teaches on the call that finds an invalid config.json and recovers once it is fixed', async () => {
    writeFileSync(join(dir, 'api_key'), 'key');
    writeFileSync(join(dir, 'config.json'), '{ not json');
    const all = tools();
    const broken = await whoAmI(all);
    writeConfig('https://redmine.example.com');
    const fixed = await whoAmI(all);
    expect(broken).toBe(
      `error: Error: ${withSetupGuidance('The Redmine config.json is not valid JSON. Fix the Redmine settings so the file holds one JSON object.')}`
    );
    expect(fixed).toBe('key@https://redmine.example.com');
  });
});
