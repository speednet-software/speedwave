import { describe, it, expect, vi } from 'vitest';
import { RefreshLock } from '@speedwave/mcp-shared';
import type { WebClient } from '@slack/web-api';
import { createToolDefinitions } from './index.js';
import type { SlackClients } from '../client.js';

const CHANNEL = 'C0123ABC456';

describe('sendChannel outputSchema', () => {
  it('declares every emitted key and emits every required key', async () => {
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
      _tokensStatus: 'present',
    };
    const { tool, handler } = createToolDefinitions(clients).find(
      (d) => d.tool.name === 'sendChannel'
    )!;

    const result = await handler({ channel: CHANNEL, message: 'Hej' });
    const body = JSON.parse((result.content[0] as { text: string }).text) as Record<
      string,
      unknown
    >;

    const declared = Object.keys(tool.outputSchema?.properties as object);
    const wrapper = ['success', 'error'];
    expect(Object.keys(body).filter((key) => !declared.includes(key))).toEqual([]);
    const required = (tool.outputSchema?.required as string[]).filter(
      (key) => !wrapper.includes(key)
    );
    expect(required.filter((key) => !(key in body))).toEqual([]);
    expect(Object.keys(body).sort()).toEqual(['channel', 'ok', 'ts']);
  });
});
