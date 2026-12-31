import {
  leaveLlmSettings,
  openAddConfigurationForm,
  openLlmSettings,
  requireLocalLlm,
  waitForLocalConnectionTestOutcome,
} from '../helpers/llm';
import { localLlmUnreachable } from '../helpers/preflight';

const OFFLINE_BASE_URL = 'http://127.0.0.1:9';

async function fill(testId: string, value: string): Promise<void> {
  await (await $(`[data-testid='${testId}']`)).setValue(value);
}

describe('Provider Error Paths', function () {
  beforeEach(async function () {
    this.timeout(30_000);
    await openLlmSettings();
    await openAddConfigurationForm('local');
  });

  afterEach(async function () {
    this.timeout(30_000);
    await leaveLlmSettings();
  });

  it('surfaces a discovery error for a bad api key', async function () {
    this.timeout(60_000);
    if (localLlmUnreachable()) this.skip();
    const local = requireLocalLlm();
    await fill('llm-config-base-url', local.baseUrl);
    await fill('llm-config-api-key', 'sk-definitely-invalid-key');
    await (await $("[data-testid='llm-config-test']")).click();

    await $("[data-testid='llm-config-test-error']").waitForExist({ timeout: 30_000 });
    expect(await $("[data-testid='llm-config-save']").isEnabled()).toBe(true);
  });

  it('surfaces a discovery error for an offline server', async function () {
    this.timeout(60_000);
    await fill('llm-config-base-url', OFFLINE_BASE_URL);
    await (await $("[data-testid='llm-config-test']")).click();

    await $("[data-testid='llm-config-test-error']").waitForExist({ timeout: 40_000 });
  });

  it('does not persist the local configuration after a failed connection test', async function () {
    this.timeout(60_000);
    await fill('llm-config-base-url', OFFLINE_BASE_URL);
    await (await $("[data-testid='llm-config-test']")).click();
    await $("[data-testid='llm-config-test-error']").waitForExist({ timeout: 40_000 });

    await (await $("[data-testid='llm-config-save']")).click();
    expect(await waitForLocalConnectionTestOutcome(40_000)).not.toBeNull();
    await $("[data-testid='llm-config-error']").waitForExist({ timeout: 40_000 });

    await leaveLlmSettings();
    await openLlmSettings();
    expect(await $('[data-kind="local"]').isExisting()).toBe(false);
  });

  it('a routable base_url alone makes the local form saveable', async function () {
    this.timeout(60_000);
    if (localLlmUnreachable()) this.skip();
    const local = requireLocalLlm();
    await fill('llm-config-base-url', local.baseUrl);
    await fill('llm-config-api-key', local.apiKey);
    await (await $("[data-testid='llm-config-test']")).click();

    expect(await waitForLocalConnectionTestOutcome(40_000)).toBeNull();
    await browser.waitUntil(async () => await $("[data-testid='llm-config-save']").isEnabled(), {
      timeout: 15_000,
      timeoutMsg: 'Save never enabled for a routable local server',
    });
  });
});
