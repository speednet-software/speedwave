import { describe, it, expect, vi, beforeEach } from 'vitest';
import { clientOf } from './test-helpers.js';
import { RefreshLock, type ToolsCallResult } from '@speedwave/mcp-shared';
import type { WebClient } from '@slack/web-api';
import { createToolDefinitions } from './index.js';
import type { SlackClients } from '../client.js';

const CHANNEL = 'C0123ABC456';
const THREAD_TS = '1717000000.000100';

const FULL_MESSAGE = {
  ts: '1796393181.958039',
  user: 'U0D62CS0L',
  text: 'test nr 2 *Sent using* <@U0A248YQSP3>',
  type: 'message',
  username: 'claude',
  thread_ts: THREAD_TS,
  reply_count: 2,
  subtype: 'bot_message',
  app_id: 'A0123',
  bot_id: 'B0123',
  files: [{ id: 'F1', name: 'a.md', title: 'A', mimetype: 'text/markdown', size: 3 }],
  attachments: [{ title: 'T', text: 'body' }],
  reactions: [{ name: 'tada', count: 1, users: ['U0D62CS0L'] }],
  blocks: [
    {
      type: 'rich_text',
      elements: [{ type: 'rich_text_section', elements: [{ type: 'text', text: 'x' }] }],
    },
  ],
};

function slackApi() {
  return {
    conversations: {
      history: vi.fn().mockResolvedValue({ ok: true, messages: [] }),
      replies: vi.fn().mockResolvedValue({ ok: true, messages: [] }),
    },
    users: { list: vi.fn().mockResolvedValue({ ok: true, members: [] }) },
  };
}

describe('extended message read', () => {
  let api: ReturnType<typeof slackApi>;
  let definitions: ReturnType<typeof createToolDefinitions>;

  const call = (name: string, params: Record<string, unknown>) =>
    definitions.find((d) => d.tool.name === name)!.handler(params);
  const messagesOf = (result: ToolsCallResult) =>
    (
      JSON.parse((result.content[0] as { text: string }).text) as {
        messages: Record<string, unknown>[];
      }
    ).messages;
  const readBlocks = async (blocks: unknown[]) => {
    api.conversations.history.mockResolvedValue({
      ok: true,
      messages: [{ ts: '1.0', user: 'U1', text: '', type: 'message', blocks }],
    });
    return messagesOf(await call('getChannelMessages', { channel: CHANNEL }))[0].blocks_text;
  };
  const schemaKeys = (name: string) => {
    const tool = definitions.find((d) => d.tool.name === name)!.tool;
    const items = (tool.outputSchema?.properties as { messages: { items: { properties: object } } })
      .messages.items;
    return Object.keys(items.properties).sort();
  };

  beforeEach(() => {
    api = slackApi();
    const clients: SlackClients = {
      user: { token: 'xoxe.test', ...api } as unknown as WebClient,
      tokenState: { accessToken: 'xoxe.test' },
      lock: new RefreshLock(),
    };
    definitions = createToolDefinitions(clientOf(clients));
  });

  it('returns subtype, app_id, bot_id and blocks_text from a channel read', async () => {
    api.conversations.history.mockResolvedValue({
      ok: true,
      messages: [
        {
          ts: '1796393181.958039',
          user: 'U0D62CS0L',
          text: 'test nr 2 *Sent using* <@U0A248YQSP3>',
          type: 'message',
          app_id: 'A0123',
          bot_id: 'B0123',
          subtype: 'bot_message',
          blocks: [
            {
              type: 'rich_text',
              elements: [
                { type: 'rich_text_section', elements: [{ type: 'text', text: 'test nr 2' }] },
              ],
            },
            {
              type: 'context',
              elements: [{ type: 'mrkdwn', text: '*Sent using* <@U0A248YQSP3>' }],
            },
          ],
        },
      ],
    });

    const [message] = messagesOf(await call('getChannelMessages', { channel: CHANNEL }));

    expect(message).toEqual({
      ts: '1796393181.958039',
      user: 'U0D62CS0L',
      text: 'test nr 2 *Sent using* <@U0A248YQSP3>',
      type: 'message',
      app_id: 'A0123',
      bot_id: 'B0123',
      subtype: 'bot_message',
      blocks_text: 'rich_text: test nr 2\ncontext: *Sent using* <@U0A248YQSP3>',
    });
  });

  it('returns the same new fields from a thread read', async () => {
    api.conversations.replies.mockResolvedValue({ ok: true, messages: [FULL_MESSAGE] });

    const [message] = messagesOf(
      await call('getThreadMessages', { channel: CHANNEL, thread_ts: THREAD_TS })
    );

    expect(message).toMatchObject({
      subtype: 'bot_message',
      app_id: 'A0123',
      bot_id: 'B0123',
      blocks_text: 'rich_text: x',
    });
  });

  it('shows the subtype of a message with empty text and no blocks', async () => {
    api.conversations.history.mockResolvedValue({
      ok: true,
      messages: [
        { ts: '1.0', user: 'USLACKBOT', text: '', type: 'message', subtype: 'huddle_thread' },
      ],
    });

    const [message] = messagesOf(await call('getChannelMessages', { channel: CHANNEL }));

    expect(message).toEqual({
      ts: '1.0',
      user: 'USLACKBOT',
      text: '',
      type: 'message',
      subtype: 'huddle_thread',
    });
  });

  it('omits the new fields when Slack returned none', async () => {
    api.conversations.history.mockResolvedValue({
      ok: true,
      messages: [{ ts: '1.0', user: 'U1', text: 'plain', type: 'message' }],
    });

    const [message] = messagesOf(await call('getChannelMessages', { channel: CHANNEL }));

    expect(message).toEqual({ ts: '1.0', user: 'U1', text: 'plain', type: 'message' });
  });

  describe('reactions', () => {
    const withReactions = [
      { name: 'white_check_mark', count: 3, users: ['U1', 'U2'] },
      { name: 'custom_party', count: 1, users: ['U9'] },
    ];

    beforeEach(() => {
      api.users.list.mockResolvedValue({
        ok: true,
        members: [
          { id: 'U1', name: 'ania', real_name: 'Anna Nowak' },
          { id: 'U2', name: 'pawel', profile: { display_name: 'pawelk' } },
        ],
      });
    });

    it('returns name, count, users and resolved authors from a channel read', async () => {
      api.conversations.history.mockResolvedValue({
        ok: true,
        messages: [
          { ts: '1.0', user: 'U1', text: 'ok?', type: 'message', reactions: withReactions },
        ],
      });

      const [message] = messagesOf(await call('getChannelMessages', { channel: CHANNEL }));

      expect(message.reactions).toEqual([
        {
          name: 'white_check_mark',
          count: 3,
          users: ['U1', 'U2'],
          authors: ['Anna Nowak', 'pawelk'],
        },
        { name: 'custom_party', count: 1, users: ['U9'], authors: [] },
      ]);
    });

    it('returns reactions from a thread read', async () => {
      api.conversations.replies.mockResolvedValue({
        ok: true,
        messages: [
          { ts: '1.0', user: 'U1', text: 'ok?', type: 'message', reactions: withReactions },
        ],
      });

      const [message] = messagesOf(
        await call('getThreadMessages', { channel: CHANNEL, thread_ts: THREAD_TS })
      );

      expect(message.reactions).toEqual([
        {
          name: 'white_check_mark',
          count: 3,
          users: ['U1', 'U2'],
          authors: ['Anna Nowak', 'pawelk'],
        },
        { name: 'custom_party', count: 1, users: ['U9'], authors: [] },
      ]);
    });

    it('has no reactions field for a message without reactions', async () => {
      api.conversations.history.mockResolvedValue({
        ok: true,
        messages: [
          { ts: '1.0', user: 'U1', text: 'a', type: 'message' },
          { ts: '2.0', user: 'U1', text: 'b', type: 'message', reactions: [] },
        ],
      });

      const messages = messagesOf(await call('getChannelMessages', { channel: CHANNEL }));

      expect(messages[0]).not.toHaveProperty('reactions');
      expect(messages[1]).not.toHaveProperty('reactions');
    });

    it('keeps the Slack count when the user list is shorter', async () => {
      api.conversations.history.mockResolvedValue({
        ok: true,
        messages: [
          {
            ts: '1.0',
            user: 'U1',
            text: 'a',
            type: 'message',
            reactions: [{ name: 'eyes', count: 120, users: ['U1'] }],
          },
        ],
      });

      const [message] = messagesOf(await call('getChannelMessages', { channel: CHANNEL }));

      expect(message.reactions).toEqual([
        { name: 'eyes', count: 120, users: ['U1'], authors: ['Anna Nowak'] },
      ]);
    });

    it('fills defaults for a named reaction Slack sent without count or users', async () => {
      api.conversations.history.mockResolvedValue({
        ok: true,
        messages: [
          { ts: '1.0', user: 'U1', text: 'a', type: 'message', reactions: [{ name: 'eyes' }] },
        ],
      });

      const [message] = messagesOf(await call('getChannelMessages', { channel: CHANNEL }));

      expect(message.reactions).toEqual([{ name: 'eyes', count: 0, users: [], authors: [] }]);
    });

    it('drops a reaction Slack sent without a name and keeps the named one next to it', async () => {
      api.conversations.history.mockResolvedValue({
        ok: true,
        messages: [
          {
            ts: '1.0',
            user: 'U1',
            text: 'a',
            type: 'message',
            reactions: [
              { count: 2, users: ['U1'] },
              { name: 'eyes', count: 1, users: ['U1'] },
            ],
          },
        ],
      });

      const [message] = messagesOf(await call('getChannelMessages', { channel: CHANNEL }));

      expect(message.reactions).toEqual([
        { name: 'eyes', count: 1, users: ['U1'], authors: ['Anna Nowak'] },
      ]);
    });

    it('omits reactions when the only reaction has no name', async () => {
      api.conversations.history.mockResolvedValue({
        ok: true,
        messages: [{ ts: '1.0', user: 'U1', text: 'a', type: 'message', reactions: [{}] }],
      });

      const [message] = messagesOf(await call('getChannelMessages', { channel: CHANNEL }));

      expect(message).not.toHaveProperty('reactions');
    });
  });

  describe('blocks_text', () => {
    it('flattens rich_text elements without structure, one line per block', async () => {
      const text = await readBlocks([
        {
          type: 'rich_text',
          elements: [
            {
              type: 'rich_text_section',
              elements: [
                { type: 'text', text: 'hi ', style: { bold: true } },
                { type: 'link', url: 'https://a.test', text: 'site' },
                { type: 'text', text: ' ' },
                { type: 'link', url: 'https://b.test' },
                { type: 'user', user_id: 'U1' },
                { type: 'channel', channel_id: 'C1' },
                { type: 'broadcast', range: 'here' },
                { type: 'usergroup', usergroup_id: 'S1' },
                { type: 'emoji', name: 'tada' },
              ],
            },
            {
              type: 'rich_text_list',
              style: 'bullet',
              elements: [
                { type: 'rich_text_section', elements: [{ type: 'text', text: 'one' }] },
                { type: 'rich_text_section', elements: [{ type: 'text', text: 'two' }] },
              ],
            },
            { type: 'rich_text_preformatted', elements: [{ type: 'text', text: 'code' }] },
            { type: 'rich_text_quote', elements: [{ type: 'text', text: 'quoted' }] },
          ],
        },
        { type: 'rich_text', elements: [] },
      ]);

      expect(text).toBe(
        'rich_text: hi site https://b.test<@U1><#C1><!here><!subteam^S1>:tada:\none\ntwo\ncode\nquoted\nrich_text: '
      );
    });

    it('flattens section, markdown and context blocks and skips the rest', async () => {
      const text = await readBlocks([
        { type: 'section', text: { type: 'mrkdwn', text: 'section text' } },
        { type: 'section', fields: [{ type: 'mrkdwn', text: 'f' }] },
        { type: 'markdown', text: '**md**' },
        {
          type: 'context',
          elements: [
            { type: 'image', image_url: 'https://i.test/a.png', alt_text: 'a' },
            { type: 'mrkdwn', text: 'one' },
            { type: 'plain_text', text: 'two' },
          ],
        },
        { type: 'divider' },
        { type: 'header', text: { type: 'plain_text', text: 'ignored' } },
      ]);

      expect(text).toBe('section: section text\nsection: \nmarkdown: **md**\ncontext: one two');
    });

    it('is absent when no block has text of a flattened type', async () => {
      expect(await readBlocks([{ type: 'divider' }])).toBeUndefined();
      expect(await readBlocks([])).toBeUndefined();
    });
  });

  describe('outputSchema', () => {
    it.each([
      ['getChannelMessages', 'history'],
      ['getThreadMessages', 'replies'],
    ] as const)('lists every field %s emits for a message', async (tool, method) => {
      api.conversations[method].mockResolvedValue({ ok: true, messages: [FULL_MESSAGE] });
      api.users.list.mockResolvedValue({
        ok: true,
        members: [{ id: 'U0D62CS0L', name: 'seb', real_name: 'Sebastian Banach' }],
      });

      const [message] = messagesOf(
        await call(tool, {
          channel: CHANNEL,
          ...(tool === 'getThreadMessages' ? { thread_ts: THREAD_TS } : {}),
        })
      );

      expect(schemaKeys(tool)).toEqual(Object.keys(message).sort());
    });
  });
});
