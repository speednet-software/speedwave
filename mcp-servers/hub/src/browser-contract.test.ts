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
    expect(metadata.map((m) => m.name)).toEqual(['listTabs', 'readPage', 'screenshot']);
    for (const m of metadata) {
      expect(validateMergeResult(SERVICE, m.name, m)).toEqual([]);
      expect(m.deferLoading).toBe(false);
      expect(m.outputSchema).toBeDefined();
    }
  });

  it('lets read-only mode call every tool', () => {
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

  it('answers readPage on a tab outside the session with the same add-tab next step', () => {
    expect(teachingText(errors.tabOutsideSession)).toBe(teachingText(errors.noSession));
  });

  it('teaches a next step when Chrome is not connected', () => {
    expect(teachingText(errors.notConnected)).toBe(
      buildTeachingMessage({
        nextStep:
          'Chrome is not connected to Speedwave. Ask the user to open Chrome with the Speedwave extension and connect it in the Speedwave panel, then call the tool again.',
      })
    );
  });

  it('teaches readPage or the project setting when screenshots are off', () => {
    expect(teachingText(errors.screenshotDisabled)).toBe(
      buildTeachingMessage({
        nextStep:
          "Screenshots are turned off for this project. Read the page with readPage, or ask the user to turn on screenshots in the project's browser settings in Speedwave.",
      })
    );
  });

  it('teaches readPage when a PII policy blocks screenshots', () => {
    expect(teachingText(errors.screenshotBlockedByPii)).toBe(
      buildTeachingMessage({
        nextStep:
          'Screenshots are off because this project has a PII policy: an image bypasses PII tokenization. Read the page with readPage.',
      })
    );
  });

  it('asks the user to bring a hidden tab to the front', () => {
    expect(teachingText(errors.tabNotVisible)).toBe(
      buildTeachingMessage({
        nextStep:
          'The tab is not visible. Ask the user to bring the tab to the front in a window that is not minimised, then call screenshot again.',
      })
    );
  });

  it('names an invalid cursor and where a valid one comes from', () => {
    expect(teachingText(errors.invalidCursor)).toBe(
      buildTeachingMessage({
        paramName: 'cursor',
        received: -1,
        correctValueTool: 'readPage',
        nextStep:
          'Call readPage without cursor for the first part, then with the cursor the previous result returned.',
      })
    );
  });
});
