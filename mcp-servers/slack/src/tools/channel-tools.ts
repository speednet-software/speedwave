/**
 * Channel Tools - Tools for Slack channel operations
 */

import {
  Tool,
  ToolDefinition,
  READ_ONLY_ANNOTATIONS,
  WRITE_ANNOTATIONS,
  META_KEYS,
  type GetClient,
} from '@speedwave/mcp-shared';
import { withValidation, withClients, failureResult, ToolResult } from './validation.js';
import { enrichMessagesWithAuthors } from '../user-directory.js';
import { SlackClients, sendChannel, readChannel, readThread, getChannels } from '../client.js';

interface SendChannelParams {
  channel: string;
  message: string;
  thread_ts?: string;
  reply_broadcast?: boolean;
}

interface GetChannelMessagesParams {
  channel: string;
  limit?: number;
  oldest?: string;
  latest?: string;
  cursor?: string;
}

interface GetThreadMessagesParams {
  channel: string;
  thread_ts: string;
  limit?: number;
  cursor?: string;
}

const MESSAGE_SCHEMA = {
  type: 'object',
  properties: {
    ts: { type: 'string', description: 'Message timestamp/ID' },
    user: { type: 'string', description: 'User ID who sent the message' },
    author: {
      type: 'string',
      description: 'Human-readable sender name; absent if unresolvable — fall back to the user ID',
    },
    text: { type: 'string', description: 'Message text content' },
    username: { type: 'string', description: 'Sender name set by an app, when present' },
    type: { type: 'string' },
    thread_ts: {
      type: 'string',
      description: 'Present when the message belongs to a thread (parent ts)',
    },
    reply_count: {
      type: 'number',
      description: 'On a thread parent: reply count — expand via getThreadMessages',
    },
    files: {
      type: 'array',
      description: 'Files uploaded with the message — read text ones via getFileContent',
      items: {
        type: 'object',
        properties: {
          id: { type: 'string' },
          name: { type: 'string' },
          title: { type: 'string' },
          mimetype: { type: 'string' },
          size: { type: 'number' },
        },
      },
    },
    attachments_text: {
      type: 'string',
      description: 'Flattened legacy-attachment text (app messages often have empty text)',
    },
    subtype: {
      type: 'string',
      description:
        'Slack message subtype, present on system and app messages (e.g. a huddle has empty text and a subtype)',
    },
    app_id: { type: 'string', description: 'ID of the Slack app that posted the message' },
    bot_id: { type: 'string', description: 'ID of the bot that posted the message' },
    blocks_text: {
      type: 'string',
      description:
        'Text of the message blocks, one line per block as "<block type>: <text>" (footers and app messages carry text only here)',
    },
    reactions: {
      type: 'array',
      description:
        'Emoji reactions on the message; absent when it has none. `users` can be shorter than `count` when Slack returns a truncated list; `authors` lists the names of the `users` that could be resolved',
      items: {
        type: 'object',
        properties: {
          name: { type: 'string', description: 'Emoji name without colons, as Slack returns it' },
          count: { type: 'number', description: 'Number of reactions, as counted by Slack' },
          users: { type: 'array', items: { type: 'string' }, description: 'User IDs who reacted' },
          authors: {
            type: 'array',
            items: { type: 'string' },
            description: 'Names of the users who reacted; an ID without a name is omitted',
          },
        },
      },
    },
  },
};

const sendChannelTool: Tool = {
  name: 'sendChannel',
  description:
    "Send a message to a Slack channel or DM conversation as the signed-in user (their name and avatar). Pass `thread_ts` to reply inside a thread instead of at channel level, in channels and DMs alike; add `reply_broadcast: true` to also surface that reply in the channel, which widens who sees it and needs its own confirmation. Irreversible and instantly visible — requires the user's explicit confirmation of the exact recipient and verbatim text, in the current conversation, before calling.",
  inputSchema: {
    type: 'object',
    properties: {
      channel: {
        type: 'string',
        description:
          'Channel name (e.g., #general), channel ID (C…), or DM conversation ID (D…/G…)',
      },
      message: { type: 'string', description: 'Message text to send' },
      thread_ts: {
        type: 'string',
        description:
          'Reply inside this thread instead of at channel level. The exact `ts` of the thread parent, copied VERBATIM from a prior getChannelMessages/getThreadMessages result (e.g. "1717000000.000100") — never reformat, round, or convert it to a number. Omit to post at channel level.',
      },
      reply_broadcast: {
        type: 'boolean',
        description:
          'Also surface the thread reply in the channel, so everyone in it sees the reply and not just thread followers. Requires `thread_ts`. Widens the audience beyond the thread, so confirm it with the user separately from the message text.',
      },
    },
    required: ['channel', 'message'],
  },
  annotations: WRITE_ANNOTATIONS,
  _meta: {
    [META_KEYS.DEFER_LOADING]: false,
    [META_KEYS.USER_SCOPED]: true,
    [META_KEYS.CURRENT_USER_TOOL]: 'getCurrentUser',
  },
  keywords: [
    'slack',
    'send',
    'message',
    'channel',
    'post',
    'write',
    'thread',
    'reply',
    'broadcast',
  ],
  example: 'await slack.sendChannel({ channel: "#general", message: "Hello!" })',
  outputSchema: {
    type: 'object',
    properties: {
      success: { type: 'boolean' },
      ok: { type: 'boolean', description: 'Slack accepted the message' },
      ts: { type: 'string', description: 'Timestamp/ID of sent message' },
      channel: { type: 'string', description: 'Channel ID where message was sent' },
      error: { type: 'string' },
    },
    required: ['success'],
  },
  inputExamples: [
    {
      description: 'Minimal: send simple message',
      input: { channel: '#general', message: 'Hello team!' },
    },
    {
      description: 'Full: send to specific channel ID',
      input: { channel: 'C0123ABC456', message: 'Deployment completed successfully! :rocket:' },
    },
    {
      description: 'Reply inside a thread',
      input: {
        channel: 'C0123ABC456',
        message: 'Picking this up now.',
        thread_ts: '1717000000.000100',
      },
    },
    {
      description: 'Reply inside a thread and surface it in the channel',
      input: {
        channel: 'C0123ABC456',
        message: 'Resolved, details in the thread.',
        thread_ts: '1717000000.000100',
        reply_broadcast: true,
      },
    },
  ],
};

const getChannelMessagesTool: Tool = {
  name: 'getChannelMessages',
  description:
    'Get one page of messages from a channel or DM conversation (newest first; accepts #name, C…, or D…/G… IDs). Iterate with `cursor` (from `next_cursor`) to read the full history. To find which messages are from or addressed to the signed-in user, first resolve their identity with getCurrentUser and compare against the `user` field.',
  inputSchema: {
    type: 'object',
    properties: {
      channel: { type: 'string', description: 'Channel ID or name' },
      limit: {
        type: 'number',
        description:
          'Max messages per page, 1-100 (default 50); out-of-range values are silently clamped to the nearest bound — see limit_used in the response',
      },
      oldest: { type: 'string', description: 'Only messages after this Slack timestamp' },
      latest: { type: 'string', description: 'Only messages before this Slack timestamp' },
      cursor: { type: 'string', description: 'Pagination cursor from a previous next_cursor' },
    },
    required: ['channel'],
  },
  annotations: READ_ONLY_ANNOTATIONS,
  _meta: {
    [META_KEYS.DEFER_LOADING]: true,
    [META_KEYS.USER_SCOPED]: true,
    [META_KEYS.CURRENT_USER_TOOL]: 'getCurrentUser',
  },
  keywords: ['slack', 'read', 'message', 'history', 'channel', 'get', 'pagination'],
  example: 'const messages = await slack.getChannelMessages({ channel: "#general", limit: 10 })',
  outputSchema: {
    type: 'object',
    properties: {
      success: { type: 'boolean' },
      messages: {
        type: 'array',
        items: MESSAGE_SCHEMA,
      },
      next_cursor: {
        type: 'string',
        description: 'Pass as `cursor` to fetch the next (older) page; absent on the last page',
      },
      has_more: { type: 'boolean', description: 'True when another page exists' },
      limit_used: {
        type: 'number',
        description: 'The page size actually used, after clamping the requested limit to 1-100',
      },
      error: { type: 'string' },
    },
    required: ['success'],
  },
  inputExamples: [
    {
      description: 'Minimal: read with defaults',
      input: { channel: '#general' },
    },
    {
      description: 'Partial: time window',
      input: { channel: '#engineering', oldest: '1717000000.000000', limit: 50 },
    },
    {
      description: 'Full: next page by cursor',
      input: { channel: 'C0123ABC456', limit: 100, cursor: 'dXNlcjpVMDYxTkZUVDI=' },
    },
  ],
};

const getThreadMessagesTool: Tool = {
  name: 'getThreadMessages',
  description:
    "Get one page of a thread's messages in a channel or DM (parent first, then replies oldest-first). Find threads via getChannelMessages entries with reply_count > 0; iterate with `cursor`. To find whether the signed-in user already replied, resolve their identity with getCurrentUser and compare against the `user` field.",
  inputSchema: {
    type: 'object',
    properties: {
      channel: { type: 'string', description: 'Channel ID or name' },
      thread_ts: {
        type: 'string',
        description:
          'The exact `ts` of the thread parent message, copied VERBATIM from a prior getChannelMessages/getThreadMessages result (e.g. "1717000000.000100") — never reformat, round, or convert it to a number',
      },
      limit: {
        type: 'number',
        description:
          'Max messages per page, 1-100 (default 50); out-of-range values are silently clamped to the nearest bound — see limit_used in the response',
      },
      cursor: { type: 'string', description: 'Pagination cursor from a previous next_cursor' },
    },
    required: ['channel', 'thread_ts'],
  },
  annotations: READ_ONLY_ANNOTATIONS,
  _meta: {
    [META_KEYS.DEFER_LOADING]: true,
    [META_KEYS.USER_SCOPED]: true,
    [META_KEYS.CURRENT_USER_TOOL]: 'getCurrentUser',
  },
  keywords: ['slack', 'thread', 'replies', 'read', 'message', 'history'],
  example:
    'const thread = await slack.getThreadMessages({ channel: "#general", thread_ts: "1717000000.000100" })',
  outputSchema: {
    type: 'object',
    properties: {
      success: { type: 'boolean' },
      messages: {
        type: 'array',
        items: MESSAGE_SCHEMA,
      },
      next_cursor: {
        type: 'string',
        description: 'Pass as `cursor` to fetch the next page; absent on the last page',
      },
      has_more: { type: 'boolean', description: 'True when another page exists' },
      limit_used: {
        type: 'number',
        description: 'The page size actually used, after clamping the requested limit to 1-100',
      },
      error: { type: 'string' },
    },
    required: ['success'],
  },
  inputExamples: [
    {
      description: 'Minimal: read a thread',
      input: { channel: '#general', thread_ts: '1717000000.000100' },
    },
    {
      description: 'Full: next page by cursor',
      input: {
        channel: 'C0123ABC456',
        thread_ts: '1717000000.000100',
        limit: 100,
        cursor: 'dXNlcjpVMDYxTkZUVDI=',
      },
    },
  ],
};

const listChannelIdsTool: Tool = {
  name: 'listChannelIds',
  description:
    'List ALL channels the signed-in user is a member of (paginated under the hood). Speedwave acts as the user — there is no bot to invite; a channel missing here means the user is not a member of it. For DMs use listDirectMessages.',
  inputSchema: {
    type: 'object',
    properties: {
      types: {
        type: 'string',
        description: 'Channel types (default: public_channel,private_channel)',
      },
    },
  },
  annotations: READ_ONLY_ANNOTATIONS,
  _meta: {
    [META_KEYS.DEFER_LOADING]: false,
    [META_KEYS.USER_SCOPED]: true,
    [META_KEYS.CURRENT_USER_TOOL]: 'getCurrentUser',
  },
  keywords: ['slack', 'channels', 'list', 'get', 'member'],
  example: 'const channels = await slack.listChannelIds()',
  outputSchema: {
    type: 'object',
    properties: {
      success: { type: 'boolean' },
      channels: {
        type: 'array',
        items: {
          type: 'object',
          properties: {
            id: {
              type: 'string',
              description: 'Channel ID — pass to getChannelMessages/sendChannel',
            },
            name: { type: 'string', description: 'Channel name' },
            is_private: { type: 'boolean' },
            is_member: { type: 'boolean' },
          },
        },
      },
      error: { type: 'string' },
    },
    required: ['success'],
  },
  inputExamples: [
    {
      description: 'List all channels (no params)',
      input: {},
    },
  ],
};

/**
 * Handler for `sendChannel` — sends a message to a channel or DM as the signed-in user.
 * @param clients - The Slack client container.
 * @param params - Message target and body.
 */
export async function handleSendChannel(
  clients: SlackClients,
  params: SendChannelParams
): Promise<ToolResult> {
  try {
    const result = await sendChannel(clients, params);
    return { success: true, data: result };
  } catch (error) {
    return failureResult('SEND_FAILED', error);
  }
}

/**
 * Handler for `getChannelMessages` — reads one page of channel history, enriched with resolved author names.
 * @param clients - The Slack client container.
 * @param params - Query params.
 */
export async function handleGetChannelMessages(
  clients: SlackClients,
  params: GetChannelMessagesParams
): Promise<ToolResult> {
  try {
    const result = await readChannel(clients, params);
    await enrichMessagesWithAuthors(clients, result.messages);
    return { success: true, data: result };
  } catch (error) {
    return failureResult('READ_FAILED', error);
  }
}

/**
 * Handler for `getThreadMessages` — reads one page of a thread's messages, enriched with resolved author names.
 * @param clients - The Slack client container.
 * @param params - Query params.
 */
export async function handleGetThreadMessages(
  clients: SlackClients,
  params: GetThreadMessagesParams
): Promise<ToolResult> {
  try {
    const result = await readThread(clients, params);
    await enrichMessagesWithAuthors(clients, result.messages);
    return { success: true, data: result };
  } catch (error) {
    return failureResult('READ_FAILED', error);
  }
}

/**
 * Handler for `listChannelIds` — lists all channels the signed-in user is a member of.
 * @param clients - The Slack client container.
 * @param params - Listing params.
 * @param params.types - Channel types to include (default: public_channel,private_channel).
 */
export async function handleListChannelIds(
  clients: SlackClients,
  params: { types?: string }
): Promise<ToolResult> {
  try {
    const result = await getChannels(clients, { types: params.types });
    const channels = result.channels || [];
    return {
      success: true,
      data: {
        channels: channels.map((ch) => ({ id: ch.id, name: ch.name, is_private: ch.is_private })),
        count: channels.length,
      },
    };
  } catch (error) {
    return failureResult('LIST_FAILED', error);
  }
}

/**
 * Tool handler function.
 * @param getClient - Returns the Slack client container for one call
 */
export function createChannelTools(getClient: GetClient<SlackClients>): ToolDefinition[] {
  const gate = withClients(getClient);

  return [
    {
      tool: sendChannelTool,
      handler: withValidation<SendChannelParams>(gate(handleSendChannel)),
    },
    {
      tool: getChannelMessagesTool,
      handler: withValidation<GetChannelMessagesParams>(gate(handleGetChannelMessages)),
    },
    {
      tool: getThreadMessagesTool,
      handler: withValidation<GetThreadMessagesParams>(gate(handleGetThreadMessages)),
    },
    {
      tool: listChannelIdsTool,
      handler: withValidation<{ types?: string }>(gate(handleListChannelIds)),
    },
  ];
}
