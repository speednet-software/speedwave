import type { ChatScheduledMessagesListResponse } from '@slack/web-api';
import { InvalidParamError } from './invalid-param.js';
import { buildOutgoingMessage } from './outgoing-message.js';
import { getChannels, resolveChannelId, slackCall, type SlackClients } from './client.js';

const MAX_SCHEDULE_AHEAD_SECONDS = 120 * 24 * 60 * 60;
const SCHEDULED_LIST_PAGE_LIMIT = 100;
const SCHEDULED_LIST_MAX_PAGES = 20;
const ISO_WITH_ZONE_RE =
  /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})(?::(\d{2})(?:\.\d+)?)?(?:Z|[+-]\d{2}:\d{2})$/;
const NOT_ISO_WITH_ZONE =
  'Pass an ISO 8601 date and time with a time zone, e.g. "2026-12-05T09:00:00+01:00" or "2026-12-05T08:00:00Z"; ask the user for the zone if it is unknown.';

type ScheduledEntry = NonNullable<ChatScheduledMessagesListResponse['scheduled_messages']>[number];

interface SlackScheduledMessage {
  scheduled_message_id: string;
  channel: string;
  channel_name?: string;
  post_at: string;
  text: string;
}

/**
 * Schedule a message as the signed-in user.
 * @param clients - The Slack client container.
 * @param params - Message target, body, send time and optional thread placement.
 * @param params.channel - Channel name (with or without `#`) or channel/DM ID.
 * @param params.message - Message text.
 * @param params.post_at - ISO 8601 send time with a time zone.
 * @param params.thread_ts - Thread parent's Slack timestamp; omit to post at channel level.
 * @param params.reply_broadcast - Also surface the thread reply in the channel; requires `thread_ts`.
 */
export async function scheduleMessage(
  clients: SlackClients,
  params: {
    channel: string;
    message: string;
    post_at: string;
    thread_ts?: string;
    reply_broadcast?: boolean;
  }
): Promise<{ scheduled_message_id?: string; channel?: string; post_at: string }> {
  const postAtSeconds = parsePostAt(params.post_at);
  const outgoing = await buildOutgoingMessage(params, (channel) =>
    resolveChannelId(clients, channel)
  );

  const result = await slackCall(clients, (c) =>
    c.chat.scheduleMessage({ ...outgoing, post_at: postAtSeconds })
  );

  return {
    scheduled_message_id: result.scheduled_message_id,
    channel: result.channel,
    post_at: params.post_at,
  };
}

/**
 * List the signed-in user's pending scheduled messages.
 * @param clients - The Slack client container.
 * @param params - Optional channel filter.
 * @param params.channel - Channel name (with or without `#`) or channel/DM ID; omit to list all.
 */
export async function listScheduledMessages(
  clients: SlackClients,
  params: { channel?: string }
): Promise<{ messages: SlackScheduledMessage[]; count: number }> {
  const channelId = params.channel ? await resolveChannelId(clients, params.channel) : undefined;

  const pending: ScheduledEntry[] = [];
  let cursor: string | undefined;
  for (let page = 0; page < SCHEDULED_LIST_MAX_PAGES; page += 1) {
    const result = await fetchScheduledPage(clients, channelId, cursor);
    pending.push(...(result.scheduled_messages ?? []));
    cursor = result.response_metadata?.next_cursor || undefined;
    if (!cursor) {
      break;
    }
  }

  const usable = pending.filter(isUsable);
  if (usable.length === 0) {
    return { messages: [], count: 0 };
  }
  const names = new Map(
    (await getChannels(clients)).channels.map((channel) => [channel.id, channel.name])
  );
  const messages = usable.map((message) => {
    const channelName = names.get(message.channel_id ?? '');
    return {
      scheduled_message_id: message.id,
      channel: message.channel_id ?? '',
      ...(channelName ? { channel_name: channelName } : {}),
      post_at: new Date(message.post_at * 1000).toISOString(),
      text: message.text ?? '',
    };
  });
  return { messages, count: messages.length };
}

/**
 * Cancel one pending scheduled message.
 * @param clients - The Slack client container.
 * @param params - Which scheduled message to cancel.
 * @param params.channel - Channel name (with or without `#`) or channel/DM ID the message was scheduled in.
 * @param params.scheduled_message_id - ID returned by scheduleMessage or listed by listScheduledMessages.
 */
export async function deleteScheduledMessage(
  clients: SlackClients,
  params: { channel: string; scheduled_message_id: string }
): Promise<void> {
  const channelId = await resolveChannelId(clients, params.channel);
  await slackCall(clients, (c) =>
    c.chat.deleteScheduledMessage({
      channel: channelId,
      scheduled_message_id: params.scheduled_message_id,
    })
  );
}

function parsePostAt(postAt: string): number {
  const fields = ISO_WITH_ZONE_RE.exec(postAt);
  if (!fields) {
    throw invalidPostAt(NOT_ISO_WITH_ZONE);
  }
  if (!hasValidCalendarFields(fields)) {
    throw invalidPostAt('This date or time does not exist. Pass a real date and time.');
  }
  const epochMs = Date.parse(postAt);
  if (Number.isNaN(epochMs)) {
    throw invalidPostAt(NOT_ISO_WITH_ZONE);
  }
  const secondsAhead = Math.floor(epochMs / 1000) - Math.floor(Date.now() / 1000);
  if (secondsAhead <= 0) {
    throw invalidPostAt('The time is in the past. Pass a time in the future.');
  }
  if (secondsAhead > MAX_SCHEDULE_AHEAD_SECONDS) {
    throw invalidPostAt(
      'Slack schedules at most 120 days ahead. Pass an earlier time, or schedule it later.'
    );
  }
  return Math.floor(epochMs / 1000);
}

function hasValidCalendarFields(match: RegExpExecArray): boolean {
  const [year, month, day, hour, minute, second] = match
    .slice(1)
    .map((field) => Number(field ?? 0));
  const daysInMonth = new Date(Date.UTC(year, month, 0)).getUTCDate();
  return (
    month >= 1 &&
    month <= 12 &&
    day >= 1 &&
    day <= daysInMonth &&
    hour <= 23 &&
    minute <= 59 &&
    second <= 59
  );
}

function invalidPostAt(nextStep: string): InvalidParamError {
  return new InvalidParamError({ paramName: 'post_at', nextStep });
}

function fetchScheduledPage(
  clients: SlackClients,
  channelId: string | undefined,
  cursor: string | undefined
) {
  return slackCall(clients, (c) =>
    c.chat.scheduledMessages.list({
      limit: SCHEDULED_LIST_PAGE_LIMIT,
      ...(channelId ? { channel: channelId } : {}),
      ...(cursor ? { cursor } : {}),
    })
  );
}

function isUsable(
  message: ScheduledEntry
): message is ScheduledEntry & { id: string; post_at: number } {
  return Boolean(message.id && message.post_at);
}
