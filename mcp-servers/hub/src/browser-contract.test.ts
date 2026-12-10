import { describe, it, expect } from 'vitest';
import { readFileSync } from 'fs';
import { fileURLToPath } from 'url';
import type { Tool } from '@speedwave/mcp-shared';
import { buildTeachingMessage } from '@speedwave/mcp-shared';
import { mergeToolWithMeta, toCamelCase, validateMergeResult } from './tool-discovery.js';
import { decideAccess } from './access-policy.js';
import type { AccessRules } from './access-config.js';

const SERVICE = 'browser';
const ALL_READ_ONLY: AccessRules = { default: 'read_only', services: {} };

interface ErrorResult {
  content: Array<{ type: string; text: string }>;
  isError: boolean;
}

function readContract<T>(name: string): T {
  const path = fileURLToPath(new URL(`./contracts/${name}`, import.meta.url));
  return JSON.parse(readFileSync(path, 'utf-8')) as T;
}

const tools = readContract<{ tools: Tool[] }>('browser-tools.json').tools;
const errors = readContract<Record<string, ErrorResult>>('browser-error-results.json');

function merged() {
  return tools.map((tool) => mergeToolWithMeta(tool, SERVICE, toCamelCase(tool.name)));
}

function teachingText(result: ErrorResult | undefined): string {
  expect(result?.isError).toBe(true);
  expect(result?.content).toHaveLength(1);
  expect(result?.content[0].type).toBe('text');
  const text = result?.content[0].text ?? '';
  expect(text.startsWith('Error: ')).toBe(true);
  return text.slice('Error: '.length);
}

describe('browser tools contract', () => {
  it('merges every tool without validation errors under the hub names', () => {
    const metadata = merged();
    expect(metadata.map((m) => m.name)).toEqual(['listTabs', 'readPage']);
    for (const m of metadata) {
      expect(validateMergeResult(SERVICE, m.name, m)).toEqual([]);
      expect(m.deferLoading).toBe(false);
      expect(m.outputSchema).toBeDefined();
    }
  });

  it('lets read-only mode call both tools', () => {
    for (const m of merged()) {
      expect(decideAccess(ALL_READ_ONLY, m)).toEqual({ allowed: true });
    }
  });
});

describe('browser error results', () => {
  it('answers a call without a session with the add-tab next step', () => {
    expect(teachingText(errors.noSession)).toBe(
      buildTeachingMessage({
        nextStep: 'Ask the user to add the tab in the Speedwave panel in Chrome.',
      })
    );
  });

  it('names the missing parameter and the tool that gives a valid value', () => {
    expect(teachingText(errors.missingTabRef)).toBe(
      buildTeachingMessage({
        paramName: 'tabRef',
        correctValueTool: 'listTabs',
        nextStep: 'Call readPage with the tabRef of a tab listTabs returns.',
      })
    );
  });

  it('teaches a next step when Chrome is not connected', () => {
    const text = teachingText(errors.notConnected);
    expect(text).toBe(buildTeachingMessage({ nextStep: text }));
    expect(text).toContain('Speedwave extension');
  });
});
