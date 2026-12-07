import { describe, it, expect, vi, beforeEach } from 'vitest';
import { mkdir, rm, writeFile } from 'fs/promises';
import path from 'path';
import { RefreshLock } from '@speedwave/mcp-shared';
import type { WebClient } from '@slack/web-api';
import { sendChannel, type SlackClients } from './client.js';
import { scheduleMessage } from './scheduled-messages.js';
import { SLACK_MESSAGE_FOOTER_FILE } from './message-settings.js';

const CHANNEL = 'C0123ABC456';
const VALID_TS = '1717000000.000100';
const FOOTER = { type: 'context', elements: [{ type: 'mrkdwn', text: '*Sent using* Speedwave' }] };

function setting(file: string, content?: string) {
  const target = path.join(process.env.TOKENS_DIR as string, file);
  return content === undefined
    ? rm(target, { force: true, recursive: true })
    : writeFile(target, content);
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
    await setting(SLACK_MESSAGE_FOOTER_FILE);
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
      await setting(SLACK_MESSAGE_FOOTER_FILE, '{"enabled":false}');

      await sendChannel(clients, { channel: CHANNEL, message: 'Hej' });

      expect(postMessage).toHaveBeenCalledWith({ channel: CHANNEL, text: 'Hej' });
    });

    it.each([
      ['not JSON', '{nope'],
      ['JSON null', 'null'],
      ['without an enabled key', '{}'],
      ['with enabled as a string', '{"enabled":"false"}'],
      ['with enabled as a number', '{"enabled":0}'],
    ])('keeps the footer on when the setting file is %s', async (_name, content) => {
      await setting(SLACK_MESSAGE_FOOTER_FILE, content);

      await sendChannel(clients, { channel: CHANNEL, message: 'Hej' });

      expect(postMessage).toHaveBeenCalledWith(
        expect.objectContaining({ blocks: [body('Hej'), FOOTER] })
      );
    });

    it('keeps the footer on when the setting file cannot be read', async () => {
      await mkdir(path.join(process.env.TOKENS_DIR as string, SLACK_MESSAGE_FOOTER_FILE));

      await sendChannel(clients, { channel: CHANNEL, message: 'Hej' });

      expect(postMessage).toHaveBeenCalledWith(
        expect.objectContaining({ blocks: [body('Hej'), FOOTER] })
      );
    });

    it('reads the setting on every send', async () => {
      await sendChannel(clients, { channel: CHANNEL, message: 'one' });
      await setting(SLACK_MESSAGE_FOOTER_FILE, '{"enabled":false}');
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

    it('sends a long message in full', async () => {
      const message = `${'a'.repeat(2000)}\n${'b'.repeat(2000)}`;

      await sendChannel(clients, { channel: CHANNEL, message });

      expect(postMessage).toHaveBeenCalledWith({
        channel: CHANNEL,
        text: `${message}\n\nSent using Speedwave`,
        blocks: [body(message), FOOTER],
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
      await setting(SLACK_MESSAGE_FOOTER_FILE, '{"enabled":false}');

      await scheduleMessage(clients, { channel: CHANNEL, message: 'Reminder', post_at: future });

      expect(scheduleApi).toHaveBeenCalledWith({
        channel: CHANNEL,
        text: 'Reminder',
        post_at: postAt,
      });
    });
  });
});
