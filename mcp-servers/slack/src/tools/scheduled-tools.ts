import {
  Tool,
  ToolDefinition,
  READ_ONLY_ANNOTATIONS,
  WRITE_ANNOTATIONS,
  META_KEYS,
  type GetClient,
} from '@speedwave/mcp-shared';
import { withValidation, withClients, failureResult, ToolResult } from './validation.js';
import type { SlackClients } from '../client.js';
import {
  scheduleMessage,
  listScheduledMessages,
  deleteScheduledMessage,
} from '../scheduled-messages.js';

interface ScheduleMessageParams {
  channel: string;
  message: string;
  post_at: string;
  thread_ts?: string;
  reply_broadcast?: boolean;
}

interface ListScheduledMessagesParams {
  channel?: string;
}

interface DeleteScheduledMessageParams {
  channel: string;
  scheduled_message_id: string;
}

const USER_SCOPED_META = {
  [META_KEYS.DEFER_LOADING]: false,
  [META_KEYS.USER_SCOPED]: true,
  [META_KEYS.CURRENT_USER_TOOL]: 'getCurrentUser',
};

const scheduleMessageTool: Tool = {
  name: 'scheduleMessage',
  description:
    "Schedule a message to a Slack channel, DM conversation or thread to be sent later as the signed-in user (their name and avatar). Text only: files cannot be scheduled. `post_at` is an ISO 8601 time WITH a time zone, in the future and at most 120 days ahead. Changing a scheduled message is deleteScheduledMessage followed by a new scheduleMessage. Requires the user's explicit confirmation of the exact recipient, verbatim text and send time (with the day of the week, in the user's time zone), in the current conversation, before calling.",
  inputSchema: {
    type: 'object',
    properties: {
      channel: {
        type: 'string',
        description:
          'Channel name (e.g., #general), channel ID (C…), or DM conversation ID (D…/G…)',
      },
      message: { type: 'string', description: 'Message text to send at post_at' },
      post_at: {
        type: 'string',
        description:
          'When to send, ISO 8601 with a time zone offset or Z (e.g. "2026-12-05T09:00:00+01:00"). Must be in the future, at most 120 days ahead.',
      },
      thread_ts: {
        type: 'string',
        description:
          'Reply inside this thread instead of at channel level. The exact `ts` of the thread parent, copied VERBATIM from a prior getChannelMessages/getThreadMessages result (e.g. "1717000000.000100"). Omit to post at channel level.',
      },
      reply_broadcast: {
        type: 'boolean',
        description:
          'Also surface the thread reply in the channel. Requires `thread_ts`. Widens the audience beyond the thread, so confirm it with the user separately from the message text.',
      },
    },
    required: ['channel', 'message', 'post_at'],
  },
  annotations: WRITE_ANNOTATIONS,
  _meta: USER_SCOPED_META,
  keywords: ['slack', 'schedule', 'later', 'message', 'send', 'delay', 'reminder', 'post'],
  example:
    'await slack.scheduleMessage({ channel: "#team", message: "Reminder: demo at 10:00", post_at: "2026-12-05T09:00:00+01:00" })',
  outputSchema: {
    type: 'object',
    properties: {
      success: { type: 'boolean' },
      scheduled_message_id: {
        type: 'string',
        description: 'Pass to deleteScheduledMessage to cancel',
      },
      channel: { type: 'string', description: 'Channel ID the message was scheduled in' },
      post_at: { type: 'string', description: 'The send time as passed in' },
      error: { type: 'string' },
    },
    required: ['success'],
  },
  inputExamples: [
    {
      description: 'Minimal: schedule a channel message',
      input: {
        channel: '#team',
        message: 'Reminder: demo at 10:00',
        post_at: '2026-12-05T09:00:00+01:00',
      },
    },
    {
      description: 'Full: schedule a thread reply and surface it in the channel',
      input: {
        channel: 'C0123ABC456',
        message: 'Resolved, details in the thread.',
        post_at: '2026-12-05T08:00:00Z',
        thread_ts: '1717000000.000100',
        reply_broadcast: true,
      },
    },
  ],
};

const listScheduledMessagesTool: Tool = {
  name: 'listScheduledMessages',
  description:
    "List the signed-in user's pending scheduled messages, with channel, send time and text. Lists only messages scheduled through the API (scheduleMessage): Slack does not show messages scheduled in the Slack app. All pages are fetched under the hood.",
  inputSchema: {
    type: 'object',
    properties: {
      channel: {
        type: 'string',
        description:
          'Only this channel: name (e.g., #general), channel ID (C…) or DM ID (D…/G…). Omit to list all.',
      },
    },
  },
  annotations: READ_ONLY_ANNOTATIONS,
  _meta: USER_SCOPED_META,
  keywords: ['slack', 'scheduled', 'list', 'queue', 'pending', 'message'],
  example: 'const pending = await slack.listScheduledMessages({ channel: "#team" })',
  outputSchema: {
    type: 'object',
    properties: {
      success: { type: 'boolean' },
      count: { type: 'number', description: 'Number of messages returned' },
      messages: {
        type: 'array',
        items: {
          type: 'object',
          properties: {
            scheduled_message_id: { type: 'string', description: 'Pass to deleteScheduledMessage' },
            channel: { type: 'string', description: 'Channel ID' },
            channel_name: {
              type: 'string',
              description: 'Channel name; absent for DMs and channels the user is not a member of',
            },
            post_at: { type: 'string', description: 'Send time, ISO 8601 in UTC' },
            text: { type: 'string', description: 'Message text' },
          },
        },
      },
      error: { type: 'string' },
    },
    required: ['success'],
  },
  inputExamples: [
    { description: 'List all scheduled messages (no params)', input: {} },
    { description: 'Only one channel', input: { channel: '#team' } },
  ],
};

const deleteScheduledMessageTool: Tool = {
  name: 'deleteScheduledMessage',
  description:
    "Cancel a pending scheduled message so it is never sent. Slack refuses it when the message was already sent or is less than 60 seconds from sending. Requires the user's explicit confirmation of which message (recipient, text, send time) is cancelled, in the current conversation, before calling.",
  inputSchema: {
    type: 'object',
    properties: {
      channel: {
        type: 'string',
        description: 'Channel the message was scheduled in: name, channel ID (C…) or DM ID (D…/G…)',
      },
      scheduled_message_id: {
        type: 'string',
        description: 'ID from scheduleMessage or listScheduledMessages (e.g. "Q0123ABC")',
      },
    },
    required: ['channel', 'scheduled_message_id'],
  },
  annotations: WRITE_ANNOTATIONS,
  _meta: USER_SCOPED_META,
  keywords: ['slack', 'scheduled', 'delete', 'cancel', 'message', 'unschedule'],
  example:
    'await slack.deleteScheduledMessage({ channel: "C0123ABC456", scheduled_message_id: "Q0123ABC" })',
  outputSchema: {
    type: 'object',
    properties: {
      success: { type: 'boolean' },
      error: { type: 'string' },
    },
    required: ['success'],
  },
  inputExamples: [
    {
      description: 'Cancel one scheduled message',
      input: { channel: 'C0123ABC456', scheduled_message_id: 'Q0123ABC' },
    },
  ],
};

/**
 * Scheduled-message tool definitions.
 * @param getClient - Returns the Slack client container for one call
 */
export function createScheduledTools(getClient: GetClient<SlackClients>): ToolDefinition[] {
  const gate = withClients(getClient);

  return [
    {
      tool: scheduleMessageTool,
      handler: withValidation<ScheduleMessageParams>(gate(handleScheduleMessage)),
    },
    {
      tool: listScheduledMessagesTool,
      handler: withValidation<ListScheduledMessagesParams>(gate(handleListScheduledMessages)),
    },
    {
      tool: deleteScheduledMessageTool,
      handler: withValidation<DeleteScheduledMessageParams>(gate(handleDeleteScheduledMessage)),
    },
  ];
}

async function handleScheduleMessage(
  clients: SlackClients,
  params: ScheduleMessageParams
): Promise<ToolResult> {
  try {
    return { success: true, data: await scheduleMessage(clients, params) };
  } catch (error) {
    return failureResult('SCHEDULE_FAILED', error);
  }
}

async function handleListScheduledMessages(
  clients: SlackClients,
  params: ListScheduledMessagesParams
): Promise<ToolResult> {
  try {
    return { success: true, data: await listScheduledMessages(clients, params) };
  } catch (error) {
    return failureResult('LIST_SCHEDULED_FAILED', error);
  }
}

async function handleDeleteScheduledMessage(
  clients: SlackClients,
  params: DeleteScheduledMessageParams
): Promise<ToolResult> {
  try {
    await deleteScheduledMessage(clients, params);
    return { success: true, data: {} };
  } catch (error) {
    return failureResult('DELETE_SCHEDULED_FAILED', error);
  }
}
