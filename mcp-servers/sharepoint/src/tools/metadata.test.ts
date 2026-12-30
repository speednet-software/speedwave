/**
 * Metadata Tests - Validates that all SharePoint tools have required metadata fields
 */

import { describe, it, expect } from 'vitest';
import { unconfiguredClient } from './test-helpers.js';
import { META_KEYS, WORKSPACE_WRITE_ANNOTATIONS } from '@speedwave/mcp-shared';
import { createToolDefinitions } from './index.js';

describe('SharePoint tool metadata', () => {
  const toolDefs = createToolDefinitions(unconfiguredClient);
  const tools = toolDefs.map((td) => td.tool);

  it('should have at least one tool registered', () => {
    expect(tools.length).toBeGreaterThan(0);
  });

  for (const tool of tools) {
    describe(`tool: ${tool.name}`, () => {
      it('should have annotations with readOnlyHint and destructiveHint', () => {
        expect(tool.annotations).toBeDefined();
        expect(typeof tool.annotations!.readOnlyHint).toBe('boolean');
        expect(typeof tool.annotations!.destructiveHint).toBe('boolean');
      });

      it('should have keywords with at least 1 entry', () => {
        expect(tool.keywords).toBeDefined();
        expect(Array.isArray(tool.keywords)).toBe(true);
        expect(tool.keywords!.length).toBeGreaterThanOrEqual(1);
        for (const kw of tool.keywords!) {
          expect(typeof kw).toBe('string');
          expect(kw.length).toBeGreaterThan(0);
        }
      });

      it('should have example as a non-empty string', () => {
        expect(tool.example).toBeDefined();
        expect(typeof tool.example).toBe('string');
        expect(tool.example!.trim().length).toBeGreaterThan(0);
      });

      it('should have _meta with the prefixed defer-loading key', () => {
        expect(tool._meta, `${tool.name} missing _meta`).toBeDefined();
        expect(
          typeof (tool._meta as Record<string, unknown>)[META_KEYS.DEFER_LOADING],
          `${tool.name} missing ${META_KEYS.DEFER_LOADING}`
        ).toBe('boolean');
      });

      it('should not use the legacy unprefixed deferLoading key', () => {
        expect(
          (tool._meta as Record<string, unknown> | undefined)?.deferLoading,
          `${tool.name} still uses legacy deferLoading`
        ).toBeUndefined();
      });
    });
  }

  it('listItems declares user-scoped identity metadata via the prefixed keys only', () => {
    const listItems = tools.find((t) => t.name === 'listItems')!;
    const meta = listItems._meta as Record<string, unknown>;
    expect(meta[META_KEYS.USER_SCOPED]).toBe(true);
    expect(meta[META_KEYS.CURRENT_USER_TOOL]).toBe('getCurrentUser');
    expect(meta.userScoped).toBeUndefined();
    expect(meta.currentUserTool).toBeUndefined();
  });

  it('no tool declares USER_SCOPED via the prefixed or the legacy key unless expected', () => {
    const userScopedNames = new Set(['listItems']);
    for (const tool of tools) {
      if (userScopedNames.has(tool.name)) continue;
      const meta = tool._meta as Record<string, unknown> | undefined;
      expect(meta?.[META_KEYS.USER_SCOPED], `${tool.name} unexpectedly user-scoped`).toBeFalsy();
      expect(meta?.userScoped, `${tool.name} uses legacy userScoped`).toBeFalsy();
    }
  });
});

const READ_ONLY_TOOL_NAMES = [
  'listFileIds',
  'getFileFull',
  'getCurrentUser',
  'listPages',
  'getPage',
  'listLists',
  'getList',
  'listItems',
  'getItem',
];

const WORKSPACE_WRITE_TOOL_NAMES = ['downloadFile'];

const CHANGING_TOOL_NAMES = [
  'uploadFile',
  'createPage',
  'updatePage',
  'addWebPart',
  'updateWebPart',
  'removeWebPart',
  'publishPage',
  'generateTableOfContents',
  'addImageWebPart',
  'createList',
  'updateList',
  'deleteList',
  'addListColumn',
  'removeListColumn',
  'createItem',
  'updateItem',
  'deleteItem',
  'deletePage',
];

describe('SharePoint read-only access annotations', () => {
  const tools = createToolDefinitions(unconfiguredClient).map((td) => td.tool);
  const names = (predicate: (hint: unknown) => boolean) =>
    tools.filter((t) => predicate(t.annotations?.readOnlyHint)).map((t) => t.name);

  it('lists every tool as reading, writing only into the workspace, or changing', () => {
    expect([...tools.map((t) => t.name)].sort()).toEqual(
      [...READ_ONLY_TOOL_NAMES, ...WORKSPACE_WRITE_TOOL_NAMES, ...CHANGING_TOOL_NAMES].sort()
    );
  });

  it('marks exactly the reading and workspace-writing tools readOnlyHint true', () => {
    expect(names((hint) => hint === true).sort()).toEqual(
      [...READ_ONLY_TOOL_NAMES, ...WORKSPACE_WRITE_TOOL_NAMES].sort()
    );
  });

  it.each(WORKSPACE_WRITE_TOOL_NAMES)('marks %s with the workspace-write annotations', (name) => {
    expect(tools.find((t) => t.name === name)?.annotations).toBe(WORKSPACE_WRITE_ANNOTATIONS);
  });

  it.each(CHANGING_TOOL_NAMES)('does not mark %s as read-only', (name) => {
    expect(tools.find((t) => t.name === name)?.annotations?.readOnlyHint).not.toBe(true);
  });
});
