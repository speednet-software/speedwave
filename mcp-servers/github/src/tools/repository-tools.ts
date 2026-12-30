/**
 * Repository Content Tools - 3 tools for GitHub repository file operations
 */

import {
  META_KEYS,
  Tool,
  ToolDefinition,
  jsonResult,
  READ_ONLY_ANNOTATIONS,
  type GetClient,
} from '@speedwave/mcp-shared';
import { GitHubClient } from '../client.js';
import { withValidation } from './validation.js';
import { TOOL_NAMES } from '../tool-names.js';

const getTreeTool: Tool = {
  name: TOOL_NAMES.GET_TREE,
  description: 'Get a repository file tree (file/directory listing), optionally recursive.',
  annotations: READ_ONLY_ANNOTATIONS,
  _meta: { [META_KEYS.DEFER_LOADING]: true },
  keywords: ['github', 'tree', 'files', 'repository', 'ls', 'directory'],
  example:
    'const { tree, count } = await github.getTree({ owner: "octocat", repo: "hello", recursive: true })',
  inputSchema: {
    type: 'object',
    properties: {
      owner: { type: 'string', description: 'Repository owner (user or org)' },
      repo: { type: 'string', description: 'Repository name' },
      ref: { type: 'string', description: "Branch/tag/SHA; default is the repo's default branch" },
      recursive: { type: 'boolean', description: 'Recurse into subdirectories' },
    },
    required: ['owner', 'repo'],
  },
  outputSchema: {
    type: 'object',
    properties: {
      success: { type: 'boolean' },
      tree: {
        type: 'array',
        items: {
          type: 'object',
          properties: {
            path: { type: 'string' },
            type: { type: 'string', enum: ['blob', 'tree'] },
            sha: { type: 'string' },
            size: { type: 'number' },
          },
        },
      },
      count: { type: 'number' },
      error: { type: 'string' },
    },
    required: ['success'],
  },
  inputExamples: [
    {
      description: 'Minimal: top-level tree of the default branch',
      input: { owner: 'octocat', repo: 'hello-world' },
    },
    {
      description: 'Partial: tree at a specific ref',
      input: { owner: 'octocat', repo: 'hello-world', ref: 'develop' },
    },
    {
      description: 'Full: recursive tree at a tag',
      input: { owner: 'octocat', repo: 'hello-world', ref: 'v1.0.0', recursive: true },
    },
  ],
};

const getFileContentsTool: Tool = {
  name: 'getFileContents',
  description:
    "Reads a file's contents from a repository. Text files are decoded to UTF-8; binary files " +
    "(images, archives, ...) are returned as raw base64 with encoding: 'base64' so content is " +
    'never corrupted. Errors if the path is a directory.',
  annotations: READ_ONLY_ANNOTATIONS,
  _meta: { [META_KEYS.DEFER_LOADING]: true },
  keywords: ['github', 'file', 'content', 'read', 'cat', 'source'],
  example:
    'const file = await github.getFileContents({ owner: "octocat", repo: "hello", path: "README.md" })',
  inputSchema: {
    type: 'object',
    properties: {
      owner: { type: 'string', description: 'Repository owner (user or org)' },
      repo: { type: 'string', description: 'Repository name' },
      path: { type: 'string', description: 'File path from the repository root' },
      ref: { type: 'string', description: "Branch/tag/SHA; default is the repo's default branch" },
    },
    required: ['owner', 'repo', 'path'],
  },
  outputSchema: {
    type: 'object',
    properties: {
      success: { type: 'boolean' },
      path: { type: 'string' },
      content: {
        type: 'string',
        description: "Decoded UTF-8 text, or raw base64 for binary files (see 'encoding')",
      },
      encoding: {
        type: 'string',
        description: "'utf-8' for decoded text, 'base64' for binary content",
      },
      sha: { type: 'string', description: 'Blob SHA' },
      size: { type: 'number' },
      error: { type: 'string' },
    },
    required: ['success'],
  },
  inputExamples: [
    {
      description: 'Minimal: read a file from the default branch',
      input: { owner: 'octocat', repo: 'hello-world', path: 'package.json' },
    },
    {
      description: 'Partial: read a nested file',
      input: { owner: 'octocat', repo: 'hello-world', path: 'src/index.ts' },
    },
    {
      description: 'Full: read a file at a specific ref',
      input: { owner: 'octocat', repo: 'hello-world', path: 'src/index.ts', ref: 'develop' },
    },
  ],
};

/**
 * Builds the repository-content tool definitions for the GitHub worker.
 * @param getClient - Reads the token file and returns the current GitHub client
 */
export function createRepositoryTools(getClient: GetClient<GitHubClient>): ToolDefinition[] {
  return [
    {
      tool: getTreeTool,
      handler: withValidation(getClient, async (c, params) => {
        const { owner, repo, ...options } = params as {
          owner: string;
          repo: string;
          ref?: string;
          recursive?: boolean;
        };
        const result = await c.getTree(owner, repo, options);
        return jsonResult({
          tree: result.map((t) => ({ path: t.path, type: t.type, sha: t.sha, size: t.size })),
          count: result.length,
        });
      }),
    },
    {
      tool: getFileContentsTool,
      handler: withValidation(getClient, async (c, params) => {
        const { owner, repo, path, ...options } = params as {
          owner: string;
          repo: string;
          path: string;
          ref?: string;
        };
        const result = await c.getFileContents(owner, repo, path, options);
        return jsonResult({
          path: result.path,
          content: result.content,
          encoding: result.encoding,
          sha: result.sha,
          size: result.size,
        });
      }),
    },
  ];
}
