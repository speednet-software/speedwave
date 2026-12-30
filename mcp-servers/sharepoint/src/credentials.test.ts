import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createClientGetter, notConfiguredMessage } from '@speedwave/mcp-shared';
import type { ToolDefinition } from '@speedwave/mcp-shared';
import { SHAREPOINT_CREDENTIALS, createSharePointClient } from './client.js';
import { createToolDefinitions } from './tools/index.js';

const COMPOSITE_SITE_ID =
  'contoso.sharepoint.com,11111111-1111-1111-1111-111111111111,22222222-2222-2222-2222-222222222222';

describe('SharePoint worker credentials', () => {
  let dir: string;
  const savedTokensDir = process.env.TOKENS_DIR;

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), 'sharepoint-credentials-'));
    process.env.TOKENS_DIR = dir;
    vi.stubGlobal(
      'fetch',
      vi.fn(async (_url: string, init: { headers: { Authorization: string } }) => ({
        ok: true,
        status: 200,
        json: async () => ({ displayName: init.headers.Authorization }),
      }))
    );
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    rmSync(dir, { recursive: true, force: true });
    if (savedTokensDir === undefined) {
      delete process.env.TOKENS_DIR;
    } else {
      process.env.TOKENS_DIR = savedTokensDir;
    }
  });

  function writeFiles(accessToken: string, siteId = COMPOSITE_SITE_ID): void {
    writeFileSync(join(dir, 'access_token'), accessToken);
    writeFileSync(join(dir, 'site_id'), siteId);
  }

  function tools(): ToolDefinition[] {
    return createToolDefinitions(
      createClientGetter({
        displayName: 'SharePoint',
        fields: SHAREPOINT_CREDENTIALS,
        makeClient: createSharePointClient,
      })
    );
  }

  async function currentUser(all: ToolDefinition[]): Promise<string> {
    const handler = all.find((d) => d.tool.name === 'getCurrentUser')!.handler;
    const result = await handler({}, {} as never);
    const body = JSON.parse(result.content[0].text as string);
    return result.isError ? `${body.code}: ${body.message}` : body.displayName;
  }

  it('uses an access token changed between two tool calls on the second call', async () => {
    writeFiles('first\n');
    const all = tools();
    const before = await currentUser(all);
    writeFiles('second\n');
    const after = await currentUser(all);
    expect(before).toBe('Bearer first');
    expect(after).toBe('Bearer second');
  });

  it('works after the files are written to a worker started without them', async () => {
    const all = tools();
    const before = await currentUser(all);
    writeFiles('late');
    const after = await currentUser(all);
    expect(before).toBe(`NOT_CONFIGURED: ${notConfiguredMessage('SharePoint')}`);
    expect(after).toBe('Bearer late');
  });

  it('answers not configured on the next call after a required file is removed', async () => {
    writeFiles('gone');
    const all = tools();
    const before = await currentUser(all);
    rmSync(join(dir, 'site_id'));
    const after = await currentUser(all);
    expect(before).toBe('Bearer gone');
    expect(after).toBe(`NOT_CONFIGURED: ${notConfiguredMessage('SharePoint')}`);
  });

  it('reports an invalid site_id on the call instead of treating it as not configured', async () => {
    writeFiles('token', 'https://contoso.sharepoint.com/sites/Speedwave');
    expect(await currentUser(tools())).toContain('HANDLER_ERROR: ');
  });

  it('reports an unreadable credential file by name', async () => {
    writeFiles('token');
    rmSync(join(dir, 'access_token'));
    mkdirSync(join(dir, 'access_token'));
    expect(await currentUser(tools())).toBe(
      "HANDLER_ERROR: Cannot read the credential file 'access_token'"
    );
  });
});
