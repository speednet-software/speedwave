/**
 * MR Notes Tools - 4 tools for GitLab MR commits, pipelines, notes
 */

import {
  Tool,
  ToolDefinition,
  jsonResult,
  READ_ONLY_ANNOTATIONS,
  WRITE_ANNOTATIONS,
  META_KEYS,
  type GetClient,
} from '@speedwave/mcp-shared';
import { GitLabClient } from '../client.js';
import { withValidation } from './validation.js';
import { TOOL_NAMES } from '../tool-names.js';

const listMrCommitsTool: Tool = {
  name: 'listMrCommits',
  description: 'List commits in a merge request',
  annotations: READ_ONLY_ANNOTATIONS,
  _meta: { [META_KEYS.DEFER_LOADING]: true },
  keywords: ['gitlab', 'merge', 'request', 'commits', 'history'],
  example:
    'const commits = await gitlab.listMrCommits({ project_id: "speedwave/core", mr_iid: 42 })',
  inputSchema: {
    type: 'object',
    properties: {
      project_id: { type: ['string', 'number'], description: 'Project ID or path' },
      mr_iid: {
        type: ['number', 'string'],
        description: 'Merge request IID as a number or string, e.g. 42 or "#42"',
      },
      limit: { type: 'number', description: 'Max results (default 20)' },
    },
    required: ['project_id', 'mr_iid'],
  },
  outputSchema: {
    type: 'object',
    properties: {
      success: { type: 'boolean' },
      commits: {
        type: 'array',
        items: {
          type: 'object',
          properties: {
            id: { type: 'string' },
            title: { type: 'string' },
            author_name: { type: 'string' },
            created_at: { type: 'string' },
          },
        },
      },
      error: { type: 'string' },
    },
    required: ['success'],
  },
  inputExamples: [
    {
      description: 'List MR commits',
      input: { project_id: 'my-group/my-project', mr_iid: 123 },
    },
  ],
};

const listMrPipelinesTool: Tool = {
  name: 'listMrPipelines',
  description: 'List pipelines associated with a merge request',
  annotations: READ_ONLY_ANNOTATIONS,
  _meta: { [META_KEYS.DEFER_LOADING]: true },
  keywords: ['gitlab', 'merge', 'request', 'pipelines', 'ci'],
  example:
    'const pipelines = await gitlab.listMrPipelines({ project_id: "speedwave/core", mr_iid: 42 })',
  inputSchema: {
    type: 'object',
    properties: {
      project_id: { type: ['string', 'number'], description: 'Project ID or path' },
      mr_iid: {
        type: ['number', 'string'],
        description: 'Merge request IID as a number or string, e.g. 42 or "#42"',
      },
      limit: { type: 'number', description: 'Max results (default 10)' },
    },
    required: ['project_id', 'mr_iid'],
  },
  outputSchema: {
    type: 'object',
    properties: {
      success: { type: 'boolean' },
      pipelines: {
        type: 'array',
        items: {
          type: 'object',
          properties: {
            id: { type: 'number' },
            status: { type: 'string' },
            ref: { type: 'string' },
            created_at: { type: 'string' },
          },
        },
      },
      error: { type: 'string' },
    },
    required: ['success'],
  },
  inputExamples: [
    {
      description: 'List MR pipelines',
      input: { project_id: 'my-group/my-project', mr_iid: 123 },
    },
  ],
};

const listMrNotesTool: Tool = {
  name: 'listMrNotes',
  description: 'List notes/comments on a merge request',
  annotations: READ_ONLY_ANNOTATIONS,
  _meta: { [META_KEYS.DEFER_LOADING]: true },
  keywords: ['gitlab', 'merge', 'request', 'notes', 'comments'],
  example: 'const notes = await gitlab.listMrNotes({ project_id: "speedwave/core", mr_iid: 42 })',
  inputSchema: {
    type: 'object',
    properties: {
      project_id: { type: ['string', 'number'], description: 'Project ID or path' },
      mr_iid: {
        type: ['number', 'string'],
        description: 'Merge request IID as a number or string, e.g. 42 or "#42"',
      },
      limit: { type: 'number', description: 'Max results (default 20)' },
    },
    required: ['project_id', 'mr_iid'],
  },
  outputSchema: {
    type: 'object',
    properties: {
      success: { type: 'boolean' },
      notes: {
        type: 'array',
        items: {
          type: 'object',
          properties: {
            id: { type: 'number' },
            body: { type: 'string' },
            author: { type: 'object' },
            created_at: { type: 'string' },
          },
        },
      },
      error: { type: 'string' },
    },
    required: ['success'],
  },
  inputExamples: [
    {
      description: 'List MR notes',
      input: { project_id: 'my-group/my-project', mr_iid: 123 },
    },
  ],
};

const createMrNoteTool: Tool = {
  name: 'createMrNote',
  description:
    'Add a comment/note to a merge request. Posted as the currently authenticated GitLab user (the configured token owner).',
  annotations: WRITE_ANNOTATIONS,
  _meta: {
    [META_KEYS.DEFER_LOADING]: true,
    [META_KEYS.USER_SCOPED]: true,
    [META_KEYS.CURRENT_USER_TOOL]: TOOL_NAMES.GET_CURRENT_USER,
  },
  keywords: ['gitlab', 'merge', 'request', 'comment', 'note'],
  example: 'await gitlab.createMrNote({ project_id: "speedwave/core", mr_iid: 42, body: "LGTM!" })',
  inputSchema: {
    type: 'object',
    properties: {
      project_id: { type: ['string', 'number'], description: 'Project ID or path' },
      mr_iid: {
        type: ['number', 'string'],
        description: 'Merge request IID as a number or string, e.g. 42 or "#42"',
      },
      body: { type: 'string', description: 'Comment body' },
    },
    required: ['project_id', 'mr_iid', 'body'],
  },
  outputSchema: {
    type: 'object',
    properties: {
      success: { type: 'boolean' },
      note: {
        type: 'object',
        properties: {
          id: { type: 'number' },
          body: { type: 'string' },
          author: { type: 'object' },
        },
      },
      error: { type: 'string' },
    },
    required: ['success'],
  },
  inputExamples: [
    {
      description: 'Add comment to MR',
      input: {
        project_id: 'my-group/my-project',
        mr_iid: 123,
        body: 'Looks good!',
      },
    },
  ],
};

/**
 * Tool handler function
 * @param getClient - Reads the credential files and returns the current GitLab client
 */
export function createMrNotesTools(getClient: GetClient<GitLabClient>): ToolDefinition[] {
  return [
    {
      tool: listMrCommitsTool,
      handler: withValidation(getClient, async (c, params) => {
        const { project_id, mr_iid, limit } = params as {
          project_id: string | number;
          mr_iid: number;
          limit?: number;
        };
        const result = await c.listMrCommits(project_id, mr_iid, limit);
        return jsonResult(result);
      }),
    },
    {
      tool: listMrPipelinesTool,
      handler: withValidation(getClient, async (c, params) => {
        const { project_id, mr_iid, limit } = params as {
          project_id: string | number;
          mr_iid: number;
          limit?: number;
        };
        const result = await c.listMrPipelines(project_id, mr_iid, limit);
        return jsonResult(result);
      }),
    },
    {
      tool: listMrNotesTool,
      handler: withValidation(getClient, async (c, params) => {
        const { project_id, mr_iid, limit } = params as {
          project_id: string | number;
          mr_iid: number;
          limit?: number;
        };
        const result = await c.listMrNotes(project_id, mr_iid, limit);
        return jsonResult(result);
      }),
    },
    {
      tool: createMrNoteTool,
      handler: withValidation(getClient, async (c, params) => {
        const { project_id, mr_iid, body } = params as {
          project_id: string | number;
          mr_iid: number;
          body: string;
        };
        const result = await c.createMrNote(project_id, mr_iid, body);
        return jsonResult(result);
      }),
    },
  ];
}
