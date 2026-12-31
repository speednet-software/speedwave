import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

import { waitForHealthy } from '../helpers/health';
import { mockDialogOpen, clearDialogMock } from '../helpers/dialog-mock';
import {
  defaultProjectSlug,
  containersRunning,
  openProjects,
  projectRegistered,
  makeDefaultProject,
  closeOpenedTab,
} from '../helpers/projects';
import { FLAKY_STEP_RETRIES, waitForShellReady } from '../helpers/shell';
import { invokeCommand } from '../helpers/tauri-invoke';

const SECOND_PROJECT_NAME = 'e2e-second';
const SECOND_PROJECT_DIR = process.env.E2E_SECOND_PROJECT_DIR || '/tmp/speedwave-e2e-project-2';
const THIRD_PROJECT_NAME = 'e2e-third';
const THIRD_PROJECT_DIR = path.join(os.tmpdir(), 'speedwave-e2e-project-3');

describe('Project Management', function () {
  before(async function () {
    this.timeout(30_000);

    const projectsNav = await $('[data-testid="nav-projects"]');
    await projectsNav.waitForExist({
      timeout: 15_000,
      timeoutMsg: 'Projects nav entry not found, earlier specs must complete successfully',
    });
  });

  describe('Add Project', function () {
    it('should open the Projects view with the project list', async function () {
      this.timeout(60_000);

      await waitForShellReady();
      await openProjects();

      const list = await $('[data-testid="project-list"]');
      expect(await list.isDisplayed()).toBe(true);
    });

    it('should show the existing e2e-test project in the list', async function () {
      this.timeout(15_000);

      const item = await $('[data-testid="project-list-item-e2e-test"]');
      await item.waitForExist({
        timeout: 10_000,
        timeoutMsg: 'project-list rendered without the e2e-test item',
      });
    });

    it('should open the create-project modal when clicking Add project', async function () {
      this.timeout(15_000);

      const addBtn = await $('[data-testid="project-list-add"]');
      expect(await addBtn.isDisplayed()).toBe(true);
      await addBtn.click();

      const modal = await $('[data-testid="create-project-modal"]');
      await modal.waitForExist({ timeout: 5_000 });
      expect(await modal.isDisplayed()).toBe(true);
    });

    it('should fill the create-project modal and add the project', async function () {
      this.timeout(180_000);

      await mockDialogOpen(SECOND_PROJECT_DIR);

      const modal = await $('[data-testid="create-project-modal"]');
      await modal.waitForExist({ timeout: 5_000 });

      const browseBtn = await modal.$('[data-testid="create-project-browse"]');
      await browseBtn.click();

      const dirInput = await modal.$('[data-testid="create-project-dir"]');
      await browser.waitUntil(async () => (await dirInput.getValue()) === SECOND_PROJECT_DIR, {
        timeout: 10_000,
        timeoutMsg: 'Project directory was not populated by the dialog stub',
      });

      const nameInput = await modal.$('[data-testid="create-project-name"]');
      await nameInput.setValue(SECOND_PROJECT_NAME);

      const submitBtn = await modal.$('[data-testid="create-project-submit"]');
      await browser.waitUntil(async () => await submitBtn.isEnabled(), {
        timeout: 5_000,
        timeoutMsg: 'Create-project submit did not become enabled',
      });
      await submitBtn.click();

      await browser.waitUntil(
        async () => {
          const errorBanner = await $('[data-testid="create-project-error"]');
          if (await errorBanner.isExisting()) {
            const errorText = await errorBanner.getText();
            throw new Error(`Add project failed with error: ${errorText}`);
          }
          return (await projectRegistered(SECOND_PROJECT_NAME)) && !(await modal.isExisting());
        },
        {
          timeout: 150_000,
          timeoutMsg: `list_projects did not hold '${SECOND_PROJECT_NAME}', add_project did not complete`,
        }
      );

      await clearDialogMock();
    });

    it('closes the tab the add opened while the new project is still starting', async function () {
      this.timeout(120_000);

      await waitForShellReady();
      await (await $('[data-testid="nav-chat"]')).click();
      await $('[data-testid="chat-tabs"]').waitForExist({
        timeout: 30_000,
        timeoutMsg: `chat tab bar never appeared: '${SECOND_PROJECT_NAME}' is already blocked, its tab cannot be closed`,
      });
      await closeOpenedTab(1, SECOND_PROJECT_NAME);
    });

    it('should list both projects in the project list', async function () {
      this.timeout(60_000);

      await waitForShellReady();
      await openProjects();

      await browser.waitUntil(
        async () => {
          const a = await $('[data-testid="project-list-item-e2e-test"]').isExisting();
          const b = await $(
            `[data-testid="project-list-item-${SECOND_PROJECT_NAME}"]`
          ).isExisting();
          return a && b;
        },
        {
          timeout: 30_000,
          timeoutMsg: 'Project list did not stabilise with both e2e-test and e2e-second',
        }
      );
    });

    it('starts the containers of the new no-provider project (its tab closed)', async function () {
      this.timeout(180_000);
      await waitForHealthy(SECOND_PROJECT_NAME);
      expect(await containersRunning(SECOND_PROJECT_NAME)).toBe(true);
    });
  });

  describe('Switch Project', function () {
    it('should switch back to e2e-test project', async function () {
      this.retries(FLAKY_STEP_RETRIES);
      this.timeout(180_000);

      await makeDefaultProject('e2e-test', 150_000);
    });

    it('should reflect the switched project in the project list', async function () {
      this.timeout(30_000);

      await openProjects();
      await $('[data-testid="project-list-default-e2e-test"]').waitForExist({ timeout: 10_000 });

      await browser.waitUntil(async () => (await defaultProjectSlug()) === 'e2e-test', {
        timeout: 10_000,
        timeoutMsg: 'list_projects default_project did not stabilise on e2e-test',
      });
    });

    it('should report healthy containers after switching back', async function () {
      this.retries(FLAKY_STEP_RETRIES);
      this.timeout(150_000);
      await waitForHealthy('e2e-test');
    });
  });

  describe('Command Palette Switch', function () {
    it('lists every project and opens one in the Projects view via the palette', async function () {
      this.timeout(240_000);
      await waitForShellReady();
      await (await $('[data-testid="nav-rail-palette"]')).click();
      await $('[data-testid="command-palette"]').waitForExist({ timeout: 10_000 });

      const secondItem = await $(`[data-testid="palette-item-project-${SECOND_PROJECT_NAME}"]`);
      await secondItem.waitForExist({ timeout: 10_000 });
      expect(await $('[data-testid="palette-item-project-e2e-test"]').isExisting()).toBe(true);

      await secondItem.click();
      await browser.waitUntil(
        async () =>
          (await (
            await $(`[data-testid="project-list-select-${SECOND_PROJECT_NAME}"]`)
          ).getAttribute('aria-current')) === 'true',
        {
          timeout: 30_000,
          timeoutMsg: 'palette project item did not open the project in the Projects view',
        }
      );
      expect(await defaultProjectSlug()).toBe('e2e-test');
    });

    it('switches back to e2e-test for the remaining specs', async function () {
      this.retries(FLAKY_STEP_RETRIES);
      this.timeout(240_000);
      await makeDefaultProject('e2e-test');
      await waitForHealthy('e2e-test');
    });
  });

  describe('Remove Project', function () {
    it('marks the default project and offers removal of the other', async function () {
      this.timeout(60_000);
      await waitForShellReady();
      await openProjects();

      expect(await $('[data-testid="project-list-default-e2e-test"]').isExisting()).toBe(true);
      expect(
        await $(`[data-testid="project-list-remove-${SECOND_PROJECT_NAME}"]`).isExisting()
      ).toBe(true);
      expect(await defaultProjectSlug()).toBe('e2e-test');
    });

    it('removes a disposable project and its list entry', async function () {
      this.timeout(420_000);
      fs.mkdirSync(THIRD_PROJECT_DIR, { recursive: true });
      await mockDialogOpen(THIRD_PROJECT_DIR);

      await waitForShellReady();
      await openProjects();
      await (await $('[data-testid="project-list-add"]')).click();
      const modal = await $('[data-testid="create-project-modal"]');
      await modal.waitForExist({ timeout: 5_000 });
      await (await modal.$('[data-testid="create-project-browse"]')).click();
      const dirInput = await modal.$('[data-testid="create-project-dir"]');
      await browser.waitUntil(async () => (await dirInput.getValue()) === THIRD_PROJECT_DIR, {
        timeout: 10_000,
        timeoutMsg: 'third project directory was not populated by the dialog stub',
      });
      await (await modal.$('[data-testid="create-project-name"]')).setValue(THIRD_PROJECT_NAME);
      await (await modal.$('[data-testid="create-project-submit"]')).click();
      await browser.waitUntil(
        async () => (await projectRegistered(THIRD_PROJECT_NAME)) && !(await modal.isExisting()),
        {
          timeout: 150_000,
          timeoutMsg: 'add_project for the disposable project did not complete',
        }
      );
      await clearDialogMock();

      await makeDefaultProject('e2e-test');

      await waitForHealthy(THIRD_PROJECT_NAME);

      // remove_project is refused while the stack start of the new project holds the project
      // lock ("A stack start or another project change is in progress"); the health report turns
      // green slightly before the lock is released, so the removal is repeated until it lands.
      const projectDropped = async (): Promise<boolean> => {
        const listed = await invokeCommand<{ projects: Array<{ name: string }> }>('list_projects');
        return listed.ok && !listed.value.projects.some((p) => p.name === THIRD_PROJECT_NAME);
      };
      await browser.waitUntil(
        async () => {
          if (await projectDropped()) return true;
          await openProjects('project-list never reopened');
          await (await $(`[data-testid="project-list-item-${THIRD_PROJECT_NAME}"]`)).moveTo();
          const confirmYes = await $(
            `[data-testid="project-list-confirm-yes-${THIRD_PROJECT_NAME}"]`
          );
          if (!(await confirmYes.isExisting())) {
            await (await $(`[data-testid="project-list-remove-${THIRD_PROJECT_NAME}"]`)).click();
          }
          await confirmYes.waitForExist({ timeout: 10_000 });
          await confirmYes.click();
          try {
            await browser.waitUntil(projectDropped, { timeout: 20_000, interval: 1_000 });
            return true;
          } catch {
            return false;
          }
        },
        {
          timeout: 120_000,
          interval: 2_000,
          timeoutMsg: 'remove_project never dropped the project',
        }
      );
      await $(`[data-testid="project-list-item-${THIRD_PROJECT_NAME}"]`).waitForExist({
        timeout: 30_000,
        reverse: true,
        timeoutMsg: 'removed project still listed in the project list',
      });
      expect(await defaultProjectSlug()).toBe('e2e-test');
      await waitForHealthy('e2e-test');
    });
  });
});
