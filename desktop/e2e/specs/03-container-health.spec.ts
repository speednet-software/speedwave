/**
 * Container Health E2E tests. Verifies VM and containers (claude, mcp_hub)
 * are running and healthy via get_system_health. Does not assert the host workers.
 */

import { execFileSync } from 'node:child_process';
import { getSystemHealth, projectIsHealthy, waitForHealthy } from '../helpers/health';

const E2E_PROJECT_NAME = 'e2e-test';

describe('Container Health', function () {
  it('should report all containers running and healthy', async function () {
    this.timeout(150_000);

    await waitForHealthy(E2E_PROJECT_NAME);

    const report = await getSystemHealth();
    if ('error' in report) {
      throw new Error(`get_system_health failed after stabilization: ${report.error}`);
    }
    expect(report.vm.running).toBe(true);
    expect(report.read_error).toBeNull();
    expect(projectIsHealthy(report, E2E_PROJECT_NAME)).toBe(true);
  });

  it('should have flock available in the WSL distro (name-store self-heal)', function () {
    if (process.platform !== 'win32') {
      this.skip();
      return;
    }
    const out = execFileSync('wsl.exe', ['-d', 'Speedwave', '--', 'command', '-v', 'flock'], {
      encoding: 'utf8',
      env: { ...process.env, WSL_UTF8: '1' },
    });
    expect(out.trim().endsWith('flock')).toBe(true);
  });
});
