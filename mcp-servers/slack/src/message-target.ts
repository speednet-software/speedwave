import { InvalidParamError } from './invalid-param.js';

const SLACK_TS_RE = /^\d+\.\d{6}$/;

/**
 * Validate the thread placement of an outgoing message and return the Slack arguments that express it; throws a teaching error for a malformed `thread_ts`, a non-boolean `reply_broadcast`, or `reply_broadcast` without `thread_ts`.
 * @param params - Thread placement of the message.
 * @param params.thread_ts - Thread parent's Slack timestamp; omit to post at channel level.
 * @param params.reply_broadcast - Also surface the thread reply in the channel; requires `thread_ts`.
 */
export function threadPlacementArgs(params: { thread_ts?: string; reply_broadcast?: boolean }) {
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

/**
 * Throw a teaching error when `value` is set but is not a genuine Slack `ts`.
 * @param value - The candidate thread timestamp, or undefined.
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
