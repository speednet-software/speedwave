/**
 * Integration Toggle E2E test.
 *
 * Covers enabling/disabling a built-in MCP integration (context7 — its api_key
 * is optional, so it toggles without credentials) across the project/LLM
 * matrix.
 *
 * Runs after spec 14 and before spec 07 (factory reset, always last).
 * All assertions use data-testid attributes, never UX-volatile text.
 */

import {
  makeDefaultProject,
  defaultProjectSlug,
  containersRunning,
  ensureProjectRunning,
} from '../helpers/projects';
import { applyPendingChangesAndWait, RESTART_WAIT_MS } from '../helpers/shell';
import { openIntegrations, toggleIntegration, rowStatus } from '../helpers/llm';

const NO_LLM_PROJECT = 'e2e-second';
const LLM_PROJECT = 'e2e-test';
const SERVICE = 'context7';

describe('Integration Toggle', function () {
  describe('no-provider project starts its stack', function () {
    before(async function () {
      this.timeout(480_000);
      if ((await defaultProjectSlug()) !== NO_LLM_PROJECT) {
        await makeDefaultProject(NO_LLM_PROJECT);
      }
      await ensureProjectRunning(NO_LLM_PROJECT);
      await openIntegrations();
    });

    it('has running containers without a provider', async function () {
      this.timeout(60_000);
      expect(await containersRunning(NO_LLM_PROJECT)).toBe(true);
    });

    it('enables the integration and applies it to the running stack', async function () {
      this.timeout(RESTART_WAIT_MS + 60_000);
      await toggleIntegration(SERVICE);
      await applyPendingChangesAndWait();
      await openIntegrations();
      await browser.waitUntil(async () => (await rowStatus(SERVICE)) === 'running', {
        timeout: 120_000,
        interval: 3_000,
        timeoutMsg: `${SERVICE} row did not reach running after enable`,
      });
      expect(await containersRunning(NO_LLM_PROJECT)).toBe(true);
    });

    it('disables the integration again', async function () {
      this.timeout(RESTART_WAIT_MS + 60_000);
      await toggleIntegration(SERVICE);
      await applyPendingChangesAndWait();
      await openIntegrations();
      await browser.waitUntil(async () => (await rowStatus(SERVICE)) === 'disabled', {
        timeout: 120_000,
        interval: 3_000,
        timeoutMsg: `${SERVICE} row did not return to disabled`,
      });
      expect(await containersRunning(NO_LLM_PROJECT)).toBe(true);
    });
  });

  describe('provider project restarts on toggle', function () {
    before(async function () {
      this.timeout(180_000);
      await makeDefaultProject(LLM_PROJECT);
      expect(await defaultProjectSlug()).toBe(LLM_PROJECT);
      await openIntegrations();
    });

    it('enables an integration and restarts to running', async function () {
      this.timeout(RESTART_WAIT_MS + 60_000);
      await toggleIntegration(SERVICE);
      await applyPendingChangesAndWait();
      await openIntegrations();
      await browser.waitUntil(async () => (await rowStatus(SERVICE)) === 'running', {
        timeout: 120_000,
        interval: 3_000,
        timeoutMsg: `${SERVICE} row did not reach running after enable`,
      });
    });

    it('disables the integration and restarts', async function () {
      this.timeout(RESTART_WAIT_MS + 60_000);
      await toggleIntegration(SERVICE);
      await applyPendingChangesAndWait();
      await openIntegrations();
      await browser.waitUntil(async () => (await rowStatus(SERVICE)) === 'disabled', {
        timeout: 120_000,
        interval: 3_000,
        timeoutMsg: `${SERVICE} row did not reach disabled after disable`,
      });
    });
  });
});
