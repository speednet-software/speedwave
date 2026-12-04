import type { ChatScheduledMessagesListResponse } from '@slack/web-api';
import { InvalidParamError } from './invalid-param.js';
import { threadPlacementArgs } from './message-target.js';
import { getChannels, resolveChannelId, slackCall, type SlackClients } from './client.js';

const MAX_SCHEDULE_AHEAD_SECONDS = 120 * 24 * 60 * 60;
const SCHEDULED_LIST_PAGE_LIMIT = 100;
const SCHEDULED_LIST_MAX_PAGES = 20;
const ISO_WITH_ZONE_RE =
  /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})(?::(\d{2})(?:\.\d+)?)?(?:Z|[+-]\d{2}:\d{2})$/;

interface SlackScheduledMessage {
  scheduled_message_id: string;
  channel: string;
  channel_name?: string;
  post_at: string;
  text: string;
}

/**
 * Schedule a message to a channel, DM or thread as the signed-in user; throws a teaching error when `post_at` is not an ISO 8601 time with a zone between now and 120 days ahead, or when the thread placement is malformed.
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
  const threadArgs = threadPlacementArgs(params);
  const channelId = await resolveChannelId(clients, params.channel);

  const result = await slackCall(clients, (c) =>
    c.chat.scheduleMessage({
      channel: channelId,
      text: params.message,
      post_at: postAtSeconds,
      ...threadArgs,
    })
  );

  return {
    scheduled_message_id: result.scheduled_message_id,
    channel: result.channel,
    post_at: params.post_at,
  };
}

/**
 * List the signed-in user's pending messages scheduled through the API, across all pages; channels are named when the user is a member of them.
 * @param clients - The Slack client container.
 * @param params - Optional channel filter.
 * @param params.channel - Channel name (with or without `#`) or channel/DM ID; omit to list all.
 */
export async function listScheduledMessages(
  clients: SlackClients,
  params: { channel?: string }
): Promise<{ messages: SlackScheduledMessage[] }> {
  const channelId = params.channel ? await resolveChannelId(clients, params.channel) : undefined;

  const pending: NonNullable<ChatScheduledMessagesListResponse['scheduled_messages']> = [];
  let cursor: string | undefined;
  for (let page = 0; page < SCHEDULED_LIST_MAX_PAGES; page += 1) {
    const result = await fetchScheduledPage(clients, channelId, cursor);
    pending.push(...(result.scheduled_messages ?? []));
    cursor = result.response_metadata?.next_cursor || undefined;
    if (!cursor) {
      break;
    }
  }

  if (pending.length === 0) {
    return { messages: [] };
  }
  const names = new Map(
    (await getChannels(clients)).channels.map((channel) => [channel.id, channel.name])
  );
  return {
    messages: pending.map((message) => {
      const channelName = names.get(message.channel_id ?? '');
      return {
        scheduled_message_id: message.id ?? '',
        channel: message.channel_id ?? '',
        ...(channelName ? { channel_name: channelName } : {}),
        post_at: new Date((message.post_at ?? 0) * 1000).toISOString(),
        text: message.text ?? '',
      };
    }),
  };
}

/**
 * Cancel one pending scheduled message; throws if Slack no longer knows it (already sent, or less than 60 seconds from sending).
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
  const epochMs = hasValidCalendarFields(postAt) ? Date.parse(postAt) : NaN;
  if (Number.isNaN(epochMs)) {
    throw invalidPostAt(
      'Pass an ISO 8601 date and time with a time zone, e.g. "2026-12-05T09:00:00+01:00" or "2026-12-05T08:00:00Z"; ask the user for the zone if it is unknown.'
    );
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

function hasValidCalendarFields(postAt: string): boolean {
  const match = ISO_WITH_ZONE_RE.exec(postAt);
  if (!match) {
    return false;
  }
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
