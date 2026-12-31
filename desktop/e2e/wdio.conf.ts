import { mkdirSync } from 'node:fs';
import { join } from 'node:path';

import { dumpContainerLogs, dumpEngineState } from './helpers/engine';
import { runPreflight } from './helpers/preflight';

const SCREENSHOT_DIR = join(process.cwd(), 'screenshots');

const FACTORY_RESET_SPEC = './specs/07-factory-reset.spec.ts';
const ALL_SPECS = [
  './specs/01-app-lifecycle.spec.ts',
  './specs/02-setup-wizard.spec.ts',
  './specs/03-container-health.spec.ts',
  './specs/04-navigation.spec.ts',
  './specs/05-settings.spec.ts',
  './specs/06-project-management.spec.ts',
  './specs/08-chat-cost-reconciliation.spec.ts',
  './specs/09-chat-conversation.spec.ts',
  './specs/10-second-project-no-llm.spec.ts',
  './specs/11-local-provider-resume.spec.ts',
  './specs/12-provider-errors.spec.ts',
  './specs/13-chat-controls.spec.ts',
  './specs/14-usage-per-project.spec.ts',
  './specs/15-integration-toggle.spec.ts',
  './specs/17-logs-diagnostics.spec.ts',
  './specs/18-anthropic-oauth-login.spec.ts',
  './specs/19-dirty-state-self-heal.spec.ts',
  './specs/20-slash-and-model-selector.spec.ts',
  './specs/21-usage-popover.spec.ts',
  './specs/22-parallel-chat-tabs.spec.ts',
  './specs/23-playwright-browser.spec.ts',
  './specs/24-llm-configurations.spec.ts',
  FACTORY_RESET_SPEC,
];

function resolveSpecs(): string[] {
  const phase = process.env.SPW_E2E_SPEC_PHASE || 'all';
  if (phase === 'pre-reset') return ALL_SPECS.filter((s) => s !== FACTORY_RESET_SPEC);
  if (phase === 'reset-only') return [FACTORY_RESET_SPEC];
  if (phase !== 'all') throw new Error(`unknown SPW_E2E_SPEC_PHASE: ${phase}`);
  return ALL_SPECS;
}

export const config = {
  runner: 'local',
  specs: resolveSpecs(),
  maxInstances: 1,
  bail: 1,

  capabilities: [{}],

  hostname: '127.0.0.1',
  port: 4445,
  path: '/',

  framework: 'mocha',
  mochaOpts: {
    timeout: 2_700_000,
    ui: 'bdd',
  },

  reporters: ['spec'],

  logLevel: 'warn',

  onPrepare: async function () {
    if (process.env.SPW_E2E_SPEC_PHASE === 'reset-only') return;
    const failures = await runPreflight();
    if (failures.length === 0) return;
    const detail = failures.map((f) => `  ✖ ${f.service}: ${f.reason}`).join('\n');
    throw new Error(`E2E preflight failed — the suite cannot produce a valid result:\n${detail}`);
  },

  afterTest: async function (
    _test: unknown,
    _context: unknown,
    { passed, skipped, error }: { passed: boolean; skipped?: boolean; error?: Error }
  ) {
    if (!passed && !skipped) await captureFailure('Test', error);
  },

  afterHook: async function (
    _test: unknown,
    _context: unknown,
    { passed, skipped, error }: { passed: boolean; skipped?: boolean; error?: Error }
  ) {
    if (!passed && !skipped && !/skip/i.test(error?.message ?? '')) {
      await captureFailure('Hook', error);
    }
  },
};

async function captureFailure(what: string, error?: Error): Promise<void> {
  if (error) console.error(`${what} failed: ${error.message}`);
  mkdirSync(SCREENSHOT_DIR, { recursive: true });
  const timestamp = new Date().toISOString().replace(/[:.]/g, '-');
  try {
    const filepath = join(SCREENSHOT_DIR, `FAIL-${timestamp}.png`);
    await browser.saveScreenshot(filepath);
    console.log(`Screenshot saved: ${filepath}`);
  } catch (e) {
    console.error(`Failed to save screenshot: ${e}`);
  }
  try {
    console.log(`Engine state saved: ${dumpEngineState(SCREENSHOT_DIR, timestamp)}`);
  } catch (e) {
    console.error(`Failed to save engine state: ${e}`);
  }
  try {
    const files = dumpContainerLogs(SCREENSHOT_DIR, timestamp);
    console.log(`Container logs saved: ${files.length} files`);
  } catch (e) {
    console.error(`Failed to save container logs: ${e}`);
  }
}
