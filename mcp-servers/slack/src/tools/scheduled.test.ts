import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { clientOf, unconfiguredClient } from './test-helpers.js';
import { RefreshLock, type ToolsCallResult } from '@speedwave/mcp-shared';
import type { WebClient } from '@slack/web-api';
import { createToolDefinitions } from './index.js';
import type { SlackClients } from '../client.js';

const NOW = new Date('2026-12-04T10:00:00Z');
const VALID_TS = '1717000000.000100';
const FUTURE = '2026-12-05T09:00:00+01:00';
const FUTURE_EPOCH = Date.parse(FUTURE) / 1000;

function slackApi() {
  return {
    chat: {
      scheduleMessage: vi.fn().mockResolvedValue({
        ok: true,
        scheduled_message_id: 'Q0123ABC',
        channel: 'C0123ABC456',
        post_at: FUTURE_EPOCH,
      }),
      scheduledMessages: { list: vi.fn().mockResolvedValue({ ok: true, scheduled_messages: [] }) },
      deleteScheduledMessage: vi.fn().mockResolvedValue({ ok: true }),
    },
    conversations: {
      list: vi.fn().mockResolvedValue({ ok: true, channels: [] }),
    },
  };
}

function presentClients(api: ReturnType<typeof slackApi>): SlackClients {
  return {
    user: { token: 'xoxe.test', ...api } as unknown as WebClient,
    tokenState: { accessToken: 'xoxe.test' },
    lock: new RefreshLock(),
  };
}

interface ListBody {
  messages: { scheduled_message_id: string; channel: string; channel_name?: string }[];
  count: number;
}

const bodyOf = (result: ToolsCallResult) =>
  JSON.parse((result.content[0] as { text: string }).text) as Record<string, unknown>;

const listBodyOf = (result: ToolsCallResult) =>
  JSON.parse((result.content[0] as { text: string }).text) as ListBody;

describe('scheduled message tools', () => {
  let api: ReturnType<typeof slackApi>;
  let call: (name: string, params: Record<string, unknown>) => Promise<ToolsCallResult>;

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(NOW);
    api = slackApi();
    const definitions = createToolDefinitions(clientOf(presentClients(api)));
    call = (name, params) => definitions.find((d) => d.tool.name === name)!.handler(params);
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  describe('scheduleMessage', () => {
    const schedule = (extra: Record<string, unknown> = {}) =>
      call('scheduleMessage', {
        channel: 'C0123ABC456',
        message: 'Reminder: demo at 10:00',
        post_at: FUTURE,
        ...extra,
      });

    const rejectedPostAt = async (postAt: string) => {
      const result = await schedule({ post_at: postAt });
      expect(result.isError).toBe(true);
      expect(api.chat.scheduleMessage).not.toHaveBeenCalled();
      return bodyOf(result);
    };

    it('schedules a message for the epoch second of post_at and returns the Slack ids', async () => {
      const body = bodyOf(await schedule());

      expect(api.chat.scheduleMessage).toHaveBeenCalledWith({
        channel: 'C0123ABC456',
        text: 'Reminder: demo at 10:00',
        post_at: FUTURE_EPOCH,
      });
      expect(body).toEqual({
        scheduled_message_id: 'Q0123ABC',
        channel: 'C0123ABC456',
        post_at: FUTURE,
      });
    });

    it('accepts a UTC time with fractional seconds', async () => {
      await schedule({ post_at: '2026-12-05T08:00:00.500Z' });

      expect(api.chat.scheduleMessage).toHaveBeenCalledWith(
        expect.objectContaining({ post_at: Date.parse('2026-12-05T08:00:00Z') / 1000 })
      );
    });

    it('resolves a channel name to its ID before scheduling', async () => {
      api.conversations.list.mockResolvedValue({
        ok: true,
        channels: [{ id: 'C0123ABC456', name: 'team' }],
      });

      await schedule({ channel: '#team' });

      expect(api.chat.scheduleMessage).toHaveBeenCalledWith(
        expect.objectContaining({ channel: 'C0123ABC456' })
      );
    });

    it('schedules into a thread, with broadcast when asked', async () => {
      await schedule({ thread_ts: VALID_TS, reply_broadcast: true });

      expect(api.chat.scheduleMessage).toHaveBeenCalledWith(
        expect.objectContaining({ thread_ts: VALID_TS, reply_broadcast: true })
      );
    });

    it.each([
      ['no time zone', '2026-12-06T07:30:00'],
      ['a date only', '2031-03-07'],
      ['free text', 'tomorrow at nine'],
      ['an out-of-range offset', '2026-12-05T09:00:00+99:99'],
    ])('rejects post_at with %s before calling Slack', async (_label, postAt) => {
      const body = await rejectedPostAt(postAt);

      expect(body.code).toBe('INVALID_PARAM');
      expect(body.message).toMatch(/^Invalid post_at\./);
      expect(body.message).toContain('time zone');
      expect(body.message).not.toContain(postAt);
    });

    it.each([
      ['an impossible time', '2026-12-05T25:00:00Z'],
      ['hour 24', '2026-12-05T24:00:00Z'],
      ['minute 60', '2026-12-05T09:60:00Z'],
      ['second 60', '2026-12-05T09:00:60Z'],
      ['a day Feb 30 in UTC', '2027-02-30T09:00:00Z'],
      ['Feb 29 in a non-leap year', '2027-02-29T09:00:00Z'],
      ['Nov 31 with an offset', '2026-11-31T09:00:00+01:00'],
      ['day 00', '2026-12-00T09:00:00Z'],
      ['month 13', '2026-13-05T09:00:00Z'],
    ])('rejects post_at with %s as a date that does not exist', async (_label, postAt) => {
      const body = await rejectedPostAt(postAt);

      expect(body.code).toBe('INVALID_PARAM');
      expect(body.message).toMatch(/^Invalid post_at\./);
      expect(body.message).toContain('does not exist');
      expect(body.message).not.toContain('time zone');
      expect(body.message).not.toContain(postAt);
    });

    it('accepts a time without seconds', async () => {
      await schedule({ post_at: '2026-12-05T09:00+01:00' });

      expect(api.chat.scheduleMessage).toHaveBeenCalledWith(
        expect.objectContaining({ post_at: Date.parse('2026-12-05T08:00:00Z') / 1000 })
      );
    });

    it('accepts Feb 29 in a leap year', async () => {
      vi.setSystemTime(new Date('2028-02-01T10:00:00Z'));

      await schedule({ post_at: '2028-02-29T09:00:00Z' });

      expect(api.chat.scheduleMessage).toHaveBeenCalledWith(
        expect.objectContaining({ post_at: Date.parse('2028-02-29T09:00:00Z') / 1000 })
      );
    });

    it('rejects Feb 29 in 2100, a non-leap century year', async () => {
      vi.setSystemTime(new Date('2100-02-01T10:00:00Z'));

      const body = await rejectedPostAt('2100-02-29T09:00:00Z');

      expect(body.message).toMatch(/^Invalid post_at\./);
    });

    it('rejects a time in the past', async () => {
      const body = await rejectedPostAt('2026-12-04T09:59:00Z');

      expect(body.message).toMatch(/^Invalid post_at\./);
      expect(body.message).toContain('in the past');
    });

    it('rejects the current second as not in the future', async () => {
      const body = await rejectedPostAt('2026-12-04T10:00:00Z');

      expect(body.message).toContain('in the past');
    });

    it('accepts exactly 120 days ahead', async () => {
      await schedule({ post_at: '2027-04-03T10:00:00Z' });

      expect(api.chat.scheduleMessage).toHaveBeenCalledTimes(1);
    });

    it('rejects one second beyond 120 days', async () => {
      const body = await rejectedPostAt('2027-04-03T10:00:01Z');

      expect(body.message).toContain('120 days');
    });

    it('rejects a malformed thread_ts before calling Slack', async () => {
      const result = await schedule({ thread_ts: '1888000000' });

      expect(bodyOf(result).message).toMatch(/^Invalid thread_ts\./);
      expect(api.chat.scheduleMessage).not.toHaveBeenCalled();
    });

    it('rejects reply_broadcast without thread_ts and a non-boolean reply_broadcast', async () => {
      const without = bodyOf(await schedule({ reply_broadcast: true }));
      const text = bodyOf(await schedule({ thread_ts: VALID_TS, reply_broadcast: 'false' }));

      expect(without.message).toMatch(/^Invalid reply_broadcast\./);
      expect(text.message).toMatch(/^Invalid reply_broadcast\./);
      expect(api.chat.scheduleMessage).not.toHaveBeenCalled();
    });

    it('rejects an unknown channel before calling Slack', async () => {
      const result = await schedule({ channel: 'no-such-channel' });

      expect(bodyOf(result).message).toMatch(/^Invalid channel\./);
      expect(api.chat.scheduleMessage).not.toHaveBeenCalled();
    });

    it.each([
      ['time_in_past', 'in the past'],
      ['time_too_far', '120 days'],
      ['restricted_too_many', '30 scheduled messages'],
      ['not_in_channel', 'not a member'],
      ['is_archived', 'archived'],
    ])('maps the Slack error %s to a readable failure', async (slackError, wording) => {
      api.chat.scheduleMessage.mockRejectedValue({ data: { error: slackError } });

      const result = await schedule();

      expect(result.isError).toBe(true);
      expect(bodyOf(result)).toEqual({
        code: 'SCHEDULE_FAILED',
        message: expect.stringContaining(wording),
      });
    });

    it('returns NOT_CONFIGURED without calling Slack when the token is missing', async () => {
      const definitions = createToolDefinitions(unconfiguredClient);

      const result = await definitions
        .find((d) => d.tool.name === 'scheduleMessage')!
        .handler({ channel: 'C0123ABC456', message: 'hi', post_at: FUTURE });

      expect(bodyOf(result).code).toBe('NOT_CONFIGURED');
      expect(api.chat.scheduleMessage).not.toHaveBeenCalled();
    });
  });

  describe('listScheduledMessages', () => {
    const pending = (id: string, channel = 'C0123ABC456') => ({
      id,
      channel_id: channel,
      post_at: FUTURE_EPOCH,
      text: `text ${id}`,
    });

    it('returns an empty list without looking up channels when nothing is pending', async () => {
      const body = listBodyOf(await call('listScheduledMessages', {}));

      expect(body).toEqual({ messages: [], count: 0 });
      expect(api.chat.scheduledMessages.list).toHaveBeenCalledWith({ limit: 100 });
      expect(api.conversations.list).not.toHaveBeenCalled();
    });

    it('returns each message with its channel name and an ISO 8601 UTC time', async () => {
      api.chat.scheduledMessages.list.mockResolvedValue({
        ok: true,
        scheduled_messages: [pending('Q1')],
      });
      api.conversations.list.mockResolvedValue({
        ok: true,
        channels: [{ id: 'C0123ABC456', name: 'team', is_member: true }],
      });

      const body = listBodyOf(await call('listScheduledMessages', {}));

      expect(body).toEqual({
        count: 1,
        messages: [
          {
            scheduled_message_id: 'Q1',
            channel: 'C0123ABC456',
            channel_name: 'team',
            post_at: '2026-12-05T08:00:00.000Z',
            text: 'text Q1',
          },
        ],
      });
    });

    it('omits the channel name for a conversation the user cannot name', async () => {
      api.chat.scheduledMessages.list.mockResolvedValue({
        ok: true,
        scheduled_messages: [pending('Q1', 'D0123ABC456')],
      });

      const body = listBodyOf(await call('listScheduledMessages', {}));

      expect(body.messages[0]).not.toHaveProperty('channel_name');
      expect(body.messages[0].channel).toBe('D0123ABC456');
    });

    it('follows the cursor until the last page', async () => {
      api.chat.scheduledMessages.list
        .mockResolvedValueOnce({
          ok: true,
          scheduled_messages: [pending('Q1')],
          response_metadata: { next_cursor: 'page2' },
        })
        .mockResolvedValueOnce({ ok: true, scheduled_messages: [pending('Q2')] });

      const body = listBodyOf(await call('listScheduledMessages', {}));

      expect(body.messages.map((m) => m.scheduled_message_id)).toEqual(['Q1', 'Q2']);
      expect(api.chat.scheduledMessages.list).toHaveBeenNthCalledWith(2, {
        limit: 100,
        cursor: 'page2',
      });
    });

    it('stops after 20 pages when Slack keeps returning a cursor', async () => {
      api.chat.scheduledMessages.list.mockResolvedValue({
        ok: true,
        scheduled_messages: [],
        response_metadata: { next_cursor: 'again' },
      });

      await call('listScheduledMessages', {});

      expect(api.chat.scheduledMessages.list).toHaveBeenCalledTimes(20);
    });

    it('filters by the resolved channel ID', async () => {
      api.conversations.list.mockResolvedValue({
        ok: true,
        channels: [{ id: 'C0123ABC456', name: 'team' }],
      });

      await call('listScheduledMessages', { channel: '#team' });

      expect(api.chat.scheduledMessages.list).toHaveBeenCalledWith({
        limit: 100,
        channel: 'C0123ABC456',
      });
    });

    it.each([
      ['an id', { channel_id: 'C0123ABC456', post_at: FUTURE_EPOCH, text: 'no id' }],
      ['a send time', { id: 'Q9', channel_id: 'C0123ABC456', text: 'no time' }],
      ['any field', {}],
    ])('skips a pending entry without %s and counts only the rest', async (_label, broken) => {
      api.chat.scheduledMessages.list.mockResolvedValue({
        ok: true,
        scheduled_messages: [broken, pending('Q1')],
      });

      const body = listBodyOf(await call('listScheduledMessages', {}));

      expect(body.messages.map((m) => m.scheduled_message_id)).toEqual(['Q1']);
      expect(body.count).toBe(1);
    });

    it('returns an empty list when every pending entry is unusable', async () => {
      api.chat.scheduledMessages.list.mockResolvedValue({ ok: true, scheduled_messages: [{}] });

      const body = listBodyOf(await call('listScheduledMessages', {}));

      expect(body).toEqual({ messages: [], count: 0 });
    });

    it('counts every message across pages', async () => {
      api.chat.scheduledMessages.list
        .mockResolvedValueOnce({
          ok: true,
          scheduled_messages: [pending('Q1'), pending('Q2')],
          response_metadata: { next_cursor: 'page2' },
        })
        .mockResolvedValueOnce({ ok: true, scheduled_messages: [pending('Q3')] });

      const body = listBodyOf(await call('listScheduledMessages', {}));

      expect(body.count).toBe(3);
    });

    it('reports a Slack failure under its own code', async () => {
      api.chat.scheduledMessages.list.mockRejectedValue({ data: { error: 'ratelimited' } });

      const result = await call('listScheduledMessages', {});

      expect(result.isError).toBe(true);
      expect(bodyOf(result).code).toBe('LIST_SCHEDULED_FAILED');
    });
  });

  describe('deleteScheduledMessage', () => {
    const cancel = () =>
      call('deleteScheduledMessage', { channel: 'C0123ABC456', scheduled_message_id: 'Q0123ABC' });

    it('cancels the message in the resolved channel', async () => {
      const result = await cancel();

      expect(result.isError).toBeUndefined();
      expect(api.chat.deleteScheduledMessage).toHaveBeenCalledWith({
        channel: 'C0123ABC456',
        scheduled_message_id: 'Q0123ABC',
      });
    });

    it('explains invalid_scheduled_message_id as already sent or about to be sent', async () => {
      api.chat.deleteScheduledMessage.mockRejectedValue({
        data: { error: 'invalid_scheduled_message_id' },
      });

      const result = await cancel();

      expect(result.isError).toBe(true);
      const body = bodyOf(result);
      expect(body.code).toBe('DELETE_SCHEDULED_FAILED');
      expect(body.message).toContain('already sent');
      expect(body.message).toContain('60 seconds');
      expect(body.message).toContain('listScheduledMessages');
    });
  });

  describe('outputSchema', () => {
    const schemaKeys = (name: string) => {
      const tool = createToolDefinitions(clientOf(presentClients(api))).find(
        (d) => d.tool.name === name
      )!;
      return Object.keys(tool.tool.outputSchema?.properties as object).sort();
    };

    it('lists the fields scheduleMessage emits', async () => {
      const body = bodyOf(
        await call('scheduleMessage', {
          channel: 'C0123ABC456',
          message: 'hi',
          post_at: FUTURE,
        })
      );

      expect(schemaKeys('scheduleMessage')).toEqual(
        [...Object.keys(body), 'error', 'success'].sort()
      );
    });

    it('lists the fields listScheduledMessages emits, entries included', async () => {
      api.chat.scheduledMessages.list.mockResolvedValue({
        ok: true,
        scheduled_messages: [
          { id: 'Q1', channel_id: 'C0123ABC456', post_at: FUTURE_EPOCH, text: 't' },
        ],
      });
      api.conversations.list.mockResolvedValue({
        ok: true,
        channels: [{ id: 'C0123ABC456', name: 'team', is_member: true }],
      });
      const body = listBodyOf(await call('listScheduledMessages', {}));
      const tool = createToolDefinitions(clientOf(presentClients(api))).find(
        (d) => d.tool.name === 'listScheduledMessages'
      )!.tool;
      const properties = tool.outputSchema?.properties as {
        messages: { items: { properties: object } };
      };

      expect(schemaKeys('listScheduledMessages')).toEqual(
        [...Object.keys(body), 'error', 'success'].sort()
      );
      expect(Object.keys(properties.messages.items.properties).sort()).toEqual(
        Object.keys(body.messages[0]).sort()
      );
    });

    it('lists no fields for deleteScheduledMessage beyond success and error', () => {
      expect(schemaKeys('deleteScheduledMessage')).toEqual(['error', 'success']);
    });
  });
});
