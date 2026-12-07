import { describe, it, expect, vi, beforeEach } from 'vitest';
import { rm, writeFile } from 'fs/promises';
import path from 'path';
import { RefreshLock } from '@speedwave/mcp-shared';
import type { WebClient } from '@slack/web-api';
import { sendChannel, type SlackClients } from './client.js';
import { scheduleMessage } from './scheduled-messages.js';

const CHANNEL = 'C0123ABC456';
const VALID_TS = '1717000000.000100';
const FOOTER = { type: 'context', elements: [{ type: 'mrkdwn', text: '*Sent using* Speedwave' }] };

function setting(file: string, content?: string) {
  const target = path.join(process.env.TOKENS_DIR as string, file);
  return content === undefined ? rm(target, { force: true }) : writeFile(target, content);
}

function body(message: string) {
  return {
    type: 'rich_text',
    elements: [{ type: 'rich_text_section', elements: [{ type: 'text', text: message }] }],
  };
}

describe('outgoing message footer', () => {
  const postMessage = vi.fn();
  const scheduleApi = vi.fn();
  const clients: SlackClients = {
    user: {
      token: 'xoxe.test',
      chat: { postMessage, scheduleMessage: scheduleApi },
    } as unknown as WebClient,
    tokenState: { accessToken: 'xoxe.test' },
    lock: new RefreshLock(),
    _tokensStatus: 'present',
  };

  beforeEach(async () => {
    vi.clearAllMocks();
    postMessage.mockResolvedValue({ ok: true, ts: VALID_TS, channel: CHANNEL });
    scheduleApi.mockResolvedValue({ ok: true, scheduled_message_id: 'Q1', channel: CHANNEL });
    await setting('message_footer.json');
    await setting('body_variant');
  });

  describe('sendChannel', () => {
    it('adds the footer block and the fallback text when the setting file is absent', async () => {
      await sendChannel(clients, { channel: CHANNEL, message: 'Hej, zaraz kogoś wyznaczę.' });

      expect(postMessage).toHaveBeenCalledWith({
        channel: CHANNEL,
        text: 'Hej, zaraz kogoś wyznaczę.\n\nSent using Speedwave',
        blocks: [body('Hej, zaraz kogoś wyznaczę.'), FOOTER],
      });
    });

    it('sends the payload as before when the footer is switched off', async () => {
      await setting('message_footer.json', '{"enabled":false}');

      await sendChannel(clients, { channel: CHANNEL, message: 'Hej' });

      expect(postMessage).toHaveBeenCalledWith({ channel: CHANNEL, text: 'Hej' });
    });

    it('keeps the footer on when the setting file is malformed', async () => {
      await setting('message_footer.json', '{nope');

      await sendChannel(clients, { channel: CHANNEL, message: 'Hej' });

      expect(postMessage).toHaveBeenCalledWith(
        expect.objectContaining({ blocks: [body('Hej'), FOOTER] })
      );
    });

    it('reads the setting on every send', async () => {
      await sendChannel(clients, { channel: CHANNEL, message: 'one' });
      await setting('message_footer.json', '{"enabled":false}');
      await sendChannel(clients, { channel: CHANNEL, message: 'two' });

      expect(postMessage).toHaveBeenNthCalledWith(
        1,
        expect.objectContaining({ blocks: expect.any(Array) })
      );
      expect(postMessage).toHaveBeenNthCalledWith(2, { channel: CHANNEL, text: 'two' });
    });

    it('keeps thread placement next to the blocks', async () => {
      await sendChannel(clients, {
        channel: CHANNEL,
        message: 'Hej',
        thread_ts: VALID_TS,
        reply_broadcast: true,
      });

      expect(postMessage).toHaveBeenCalledWith({
        channel: CHANNEL,
        text: 'Hej\n\nSent using Speedwave',
        blocks: [body('Hej'), FOOTER],
        thread_ts: VALID_TS,
        reply_broadcast: true,
      });
    });

    it('formats the body with the variant named in body_variant', async () => {
      await setting('body_variant', 'section');
      await sendChannel(clients, { channel: CHANNEL, message: '*bold*' });
      await setting('body_variant', 'markdown');
      await sendChannel(clients, { channel: CHANNEL, message: '*bold*' });

      expect(postMessage).toHaveBeenNthCalledWith(
        1,
        expect.objectContaining({
          blocks: [{ type: 'section', text: { type: 'mrkdwn', text: '*bold*' } }, FOOTER],
        })
      );
      expect(postMessage).toHaveBeenNthCalledWith(
        2,
        expect.objectContaining({ blocks: [{ type: 'markdown', text: '**bold**' }, FOOTER] })
      );
    });

    it('sends a message over 3000 characters in full in every variant', async () => {
      const message = `${'a'.repeat(2000)}\n${'b'.repeat(2000)}`;
      const sent = async (variant: string) => {
        await setting('body_variant', variant);
        postMessage.mockClear();
        await sendChannel(clients, { channel: CHANNEL, message });
        return postMessage.mock.calls[0][0];
      };

      expect((await sent('rich_text')).blocks).toEqual([body(message), FOOTER]);
      expect((await sent('section')).blocks).toHaveLength(3);
      expect((await sent('markdown')).blocks).toEqual([
        { type: 'markdown', text: message },
        FOOTER,
      ]);
      expect((await sent('markdown')).text).toBe(`${message}\n\nSent using Speedwave`);
    });

    it('sends only the footer block for a blank message', async () => {
      await sendChannel(clients, { channel: CHANNEL, message: '' });

      expect(postMessage).toHaveBeenCalledWith({
        channel: CHANNEL,
        text: '\n\nSent using Speedwave',
        blocks: [FOOTER],
      });
    });
  });

  describe('scheduleMessage', () => {
    const future = new Date(Date.now() + 24 * 3600 * 1000).toISOString();
    const postAt = Math.floor(Date.parse(future) / 1000);

    it('adds the footer block and fallback text', async () => {
      await scheduleMessage(clients, { channel: CHANNEL, message: 'Reminder', post_at: future });

      expect(scheduleApi).toHaveBeenCalledWith({
        channel: CHANNEL,
        text: 'Reminder\n\nSent using Speedwave',
        blocks: [body('Reminder'), FOOTER],
        post_at: postAt,
      });
    });

    it('schedules the payload as before when the footer is switched off', async () => {
      await setting('message_footer.json', '{"enabled":false}');

      await scheduleMessage(clients, { channel: CHANNEL, message: 'Reminder', post_at: future });

      expect(scheduleApi).toHaveBeenCalledWith({
        channel: CHANNEL,
        text: 'Reminder',
        post_at: postAt,
      });
    });
  });
});
