import { InvalidParamError } from './invalid-param.js';
import { FOOTER_PLAIN_TEXT, bodyBlocks, footerBlock } from './message-blocks.js';
import { isMessageFooterEnabled, readBodyVariant } from './message-settings.js';

const SLACK_TS_RE = /^\d+\.\d{6}$/;

/**
 * Build the Slack arguments of an outgoing message.
 * @param params - Target, text and thread placement.
 * @param params.channel - Channel name or ID.
 * @param params.message - Message text.
 * @param params.thread_ts - Thread parent's Slack timestamp.
 * @param params.reply_broadcast - Also surface the thread reply in the channel.
 * @param resolveChannel - Resolves a channel name or ID to a channel ID.
 */
export async function buildOutgoingMessage(
  params: { channel: string; message: string; thread_ts?: string; reply_broadcast?: boolean },
  resolveChannel: (channel: string) => Promise<string>
) {
  const threadArgs = threadPlacementArgs(params);
  const channel = await resolveChannel(params.channel);
  if (!(await isMessageFooterEnabled())) {
    return { channel, text: params.message, ...threadArgs };
  }
  const blocks = [...bodyBlocks(params.message, await readBodyVariant()), footerBlock()];
  return {
    channel,
    text: `${params.message}\n\n${FOOTER_PLAIN_TEXT}`,
    blocks,
    ...threadArgs,
  };
}

/**
 * Build the comment arguments of a file share: `initial_comment` as before, or blocks with the footer when it is on.
 * @param initialComment - Comment text, if any.
 */
export async function buildUploadComment(initialComment?: string) {
  if (!(await isMessageFooterEnabled())) {
    return initialComment ? { initial_comment: initialComment } : {};
  }
  return {
    blocks: [...bodyBlocks(initialComment ?? '', await readBodyVariant()), footerBlock()],
  };
}

/**
 * Assert `value`, when set, is a Slack `ts`.
 * @param value - The thread timestamp, or undefined.
 */
export function assertThreadTsShape(value: string | undefined): void {
  if (value && !SLACK_TS_RE.test(value)) {
    throw new InvalidParamError({
      paramName: 'thread_ts',
      correctValueTool: 'getChannelMessages',
      nextStep:
        'Slack silently accepts a malformed thread_ts and posts to the channel instead of the thread. ' +
        'Copy the ts exactly as returned by getChannelMessages or getThreadMessages ' +
        '(e.g. "1717000000.000100"); never reformat or round it.',
    });
  }
}

function threadPlacementArgs(params: { thread_ts?: string; reply_broadcast?: boolean }) {
  assertThreadTsShape(params.thread_ts);
  const broadcast = params.reply_broadcast ?? false;
  if (typeof broadcast !== 'boolean') {
    throw new InvalidParamError({
      paramName: 'reply_broadcast',
      nextStep:
        'Pass true or false; the string "false" would be read as true and surface the reply to the whole channel.',
    });
  }
  if (broadcast && !params.thread_ts) {
    throw new InvalidParamError({
      paramName: 'reply_broadcast',
      nextStep:
        'reply_broadcast surfaces a thread reply in the channel, so it needs thread_ts: pass the thread ' +
        'parent ts copied from getChannelMessages or getThreadMessages, or drop reply_broadcast to post at channel level.',
    });
  }
  if (!params.thread_ts) {
    return {};
  }
  return broadcast
    ? { thread_ts: params.thread_ts, reply_broadcast: true }
    : { thread_ts: params.thread_ts };
}
