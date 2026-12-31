import { describe, it, expect, vi } from 'vitest';
import { clientOf } from './test-helpers.js';
import { RefreshLock } from '@speedwave/mcp-shared';
import type { WebClient } from '@slack/web-api';
import { createToolDefinitions } from './index.js';
import type { SlackClients } from '../client.js';

const CHANNEL = 'C0123ABC456';

describe('sendChannel outputSchema', () => {
  it('declares every emitted key', async () => {
    const api = {
      token: 'xoxe.test',
      chat: {
        postMessage: vi
          .fn()
          .mockResolvedValue({ ok: true, ts: '1717000000.000100', channel: CHANNEL }),
      },
    };
    const clients: SlackClients = {
      user: api as unknown as WebClient,
      tokenState: { accessToken: 'xoxe.test' },
      lock: new RefreshLock(),
    };
    const { tool, handler } = createToolDefinitions(clientOf(clients)).find(
      (d) => d.tool.name === 'sendChannel'
    )!;

    const result = await handler({ channel: CHANNEL, message: 'Hej' });
    const body = JSON.parse((result.content[0] as { text: string }).text) as Record<
      string,
      unknown
    >;

    const declared = Object.keys(tool.outputSchema?.properties as object);
    expect(Object.keys(body).filter((key) => !declared.includes(key))).toEqual([]);
    expect(Object.keys(body).sort()).toEqual(['channel', 'ok', 'ts']);
  });
});
