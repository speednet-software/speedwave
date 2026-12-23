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
    expect(metadata.map((m) => m.name)).toEqual([
      'listTabs',
      'readPage',
      'screenshot',
      'navigate',
      'openTab',
      'closeTab',
      'scroll',
      'click',
      'type',
      'select',
      'pressKey',
      'hover',
      'wait',
      'dialogRespond',
      'upload',
    ]);
    for (const m of metadata) {
      expect(validateMergeResult(SERVICE, m.name, m)).toEqual([]);
      expect(m.deferLoading).toBe(false);
      expect(m.outputSchema).toBeDefined();
    }
  });

  it('lets read-only mode call the view tools and blocks the browse and act tools', () => {
    const allowed = merged()
      .filter((m) => decideAccess(ALL_READ_ONLY, m).allowed)
      .map((m) => m.name);
    expect(allowed).toEqual(['listTabs', 'readPage', 'screenshot']);
    for (const m of merged().filter((m) => !allowed.includes(m.name))) {
      expect(decideAccess(ALL_READ_ONLY, m)).toMatchObject({ allowed: false, reason: 'read-only' });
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
  it.each([
    [
      'sessionBusy',
      'The browser is in a Speedwave session of another project. Ask the user to end that session in the Speedwave panel in Chrome and add the tab for this project.',
    ],
    [
      'blockedByOtherExtension',
      "Another browser extension, such as a password manager, paused the agent on this tab. Ask the user to close that extension's menu on the page; the agent resumes on its own. Then call the tool again.",
    ],
    [
      'stoppedByUser',
      'The user stopped the agent in Chrome. Ask the user to resume it in the Speedwave panel in Chrome before you call the tool again.',
    ],
    [
      'auditUnavailable',
      'Speedwave could not write the browser audit log, so it refuses browser calls. Ask the user to free disk space and check the Speedwave Desktop log, then call the tool again.',
    ],
    [
      'projectNotActive',
      'This project detects personal data with a model that runs only for the project open in Speedwave Desktop. Ask the user to open this project in Speedwave Desktop, then call the tool again.',
    ],
  ])('teaches the next step of %s', (sample, nextStep) => {
    expect(teachingText(errors[sample])).toBe(buildTeachingMessage({ nextStep }));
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

describe('browser browse-level error results', () => {
  it('teaches to follow a link when the model built an address', () => {
    expect(teachingText(errors.urlNotFromPage)).toBe(
      buildTeachingMessage({
        nextStep:
          "Open pages by following a link: pass the linkRef of a link from readPage. A url is accepted only as the start address of a site on this project's allowlist, or on a site where the user allowed the agent to build addresses in Speedwave Desktop.",
      })
    );
  });

  it('names an embedded frame link as an invalid linkRef', () => {
    expect(teachingText(errors.frameLinkRef)).toBe(
      buildTeachingMessage({
        paramName: 'linkRef',
        received: 'f1e2',
        nextStep:
          "Links inside embedded frames cannot be followed. Use a link of the page itself, or ask the user to open the frame's page in a tab.",
      })
    );
  });

  it.each([
    [
      'browseDisabled',
      "This project lets the agent only read the tabs the user adds. Ask the user to choose Browse in the project's browser settings in Speedwave Desktop.",
    ],
    [
      'readOnly',
      'Read-only mode lets the agent only read the tabs the user adds. Ask the user to open the page and add the tab in the Speedwave panel in Chrome.',
    ],
    [
      'tabNotOpenedByAgent',
      'closeTab closes only tabs the agent opened with openTab. Ask the user to close this tab.',
    ],
    [
      'originNotAllowed',
      "This site is not on the project's site list, and the user cannot approve it in Chrome: Speedwave asks only about a site that can be added to the list (not an IP address, for example), and not when the step is the user's. Do not open the site or act on it; ask the user to do this step themselves.",
    ],
    [
      'originDeniedFixed',
      'Speedwave never opens this kind of site (browser settings, extension stores, password managers, account and sign-in pages, the Google Workspace admin console). Ask the user to open it themselves.',
    ],
    [
      'consentPending',
      'The user has to approve this in the Speedwave panel in Chrome. Call the same tool again with the same arguments right away, without ending your reply: the repeated call waits for the same request. When the request expires after 10 minutes, the call returns CONSENT_EXPIRED: tell the user the approval did not come.',
    ],
    [
      'consentDenied',
      'The user declined this site in the Speedwave panel in Chrome. Do not open it or read a tab on it again in this session; close such a tab if you opened it, or move it with navigate and a url.',
    ],
    [
      'staleRef',
      'The link is not on the page the tab shows now. Call readPage again and use a linkRef from the new text.',
    ],
    [
      'navBlocked',
      'The site answered with a file download, which Speedwave blocks. Ask the user to download the file themselves.',
    ],
    [
      'navigationFailed',
      'The page did not load. Check the link, or ask the user to look at the tab.',
    ],
  ])('teaches the next step of %s', (sample, nextStep) => {
    expect(teachingText(errors[sample])).toBe(buildTeachingMessage({ nextStep }));
  });
});

describe('browser act-level error results', () => {
  it.each([
    [
      'actDisabled',
      "This project does not let the agent act on pages. Ask the user to choose Browse and act in the project's browser settings in Speedwave Desktop.",
    ],
    [
      'updateExtension',
      'The Speedwave extension in Chrome is too old to let the agent act. Ask the user to update the Speedwave extension, then call the tool again.',
    ],
    [
      'sensitivePagesUnchecked',
      'This project lists sensitive pages, and the Speedwave extension in Chrome is too old to keep the agent off them, so Speedwave reads no page in this browser. Ask the user to update the Speedwave extension.',
    ],
    [
      'actionPending',
      'The user has to approve this in the Speedwave panel in Chrome. Call the same tool again with the same arguments right away, without ending your reply: the repeated call waits for the same request. When the request expires after 10 minutes, the call returns CONSENT_EXPIRED: tell the user the approval did not come.',
    ],
    [
      'userStep',
      "This step is the user's: signing in. Ask the user to do it in the tab, then read the page again and continue.",
    ],
    [
      'userDenied',
      'The user refused this action in the Speedwave panel in Chrome. Do not repeat it; ask the user how to continue.',
    ],
    [
      'notPrepared',
      'The browser no longer holds this prepared action: another action on the tab, a Stop or a restart of the Speedwave extension dropped it, so nothing was done. Call readPage again and repeat the action with a ref from the new text.',
    ],
    [
      'prepareExpired',
      "The prepared action expired before it ran, for example while it waited for the user's approval, so nothing was done. Call readPage again and repeat the action.",
    ],
    [
      'targetChanged',
      'The element changed after the preparation (it moved, was replaced or its label or form changed), so the action was stopped. Call readPage again and repeat the action with a ref from the new text. For a coordinate, typing without ref or a key chord, the element under the point or the focused element changed: take a new screenshot, click the cell again and repeat the action.',
    ],
    [
      'targetObscured',
      'Another element, such as an overlay, a banner or a cookie notice, lies over the target at the click point, so nothing was clicked. Close it or scroll past it, call readPage, then try the action again.',
    ],
  ])('teaches the next step of %s', (sample, nextStep) => {
    expect(teachingText(errors[sample])).toBe(buildTeachingMessage({ nextStep }));
  });

  it('names a key pressKey refuses and the keys it takes', () => {
    expect(teachingText(errors.pressKeyShortcut)).toBe(
      buildTeachingMessage({
        paramName: 'key',
        received: 'Ctrl+V',
        nextStep:
          'Pass one of ArrowUp, ArrowDown, ArrowLeft, ArrowRight, Escape, PageUp, PageDown, Home, End, Enter, Backspace, Delete, or, on a site that works from screenshots, one of the chords the pressKey description lists, such as Tab or Ctrl+B. Type letters and digits with the type tool; copy, cut, paste and other shortcuts are not available.',
      })
    );
  });

  it('teaches where a point of a screenshot works', () => {
    expect(teachingText(errors.screenshotsOff)).toBe(
      buildTeachingMessage({
        nextStep:
          "A coordinate, typing without ref and key chords work only on a site where the user turned on Work from screenshots in Speedwave Desktop, at the Browse and act level with screenshots and Show what the agent does on. Use a ref from readPage, or ask the user to turn on Work from screenshots for the site in the project's browser settings in Speedwave Desktop.",
      })
    );
  });

  it('names an upload path outside the project', () => {
    expect(teachingText(errors.uploadOutsideProject)).toBe(
      buildTeachingMessage({
        paramName: 'files',
        received: '../poza.txt',
        nextStep:
          'The path leads outside the project directory, through .. or a link. Upload only files that are inside the project.',
      })
    );
  });
});
