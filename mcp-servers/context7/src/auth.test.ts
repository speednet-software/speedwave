/**
 * Verifies mcp-context7 reads MCP_CONTEXT7_AUTH_TOKEN before starting.
 */

import { describe, it, expect } from 'vitest';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';

const exec = promisify(execFile);

const WORKER_CWD = new URL('..', import.meta.url).pathname;

/** Spawn the worker once and capture its stdout/stderr/exit. */
async function runWorker(env: NodeJS.ProcessEnv): Promise<{
  code: number;
  stdout: string;
  stderr: string;
}> {
  try {
    const result = await exec('node', ['dist/index.js'], {
      cwd: WORKER_CWD,
      env: { ...process.env, ...env },
      timeout: 4000,
    });
    return { code: 0, stdout: result.stdout, stderr: result.stderr };
  } catch (error: unknown) {
    const e = error as { code?: number; stdout?: string; stderr?: string };
    return { code: e.code ?? 1, stdout: e.stdout ?? '', stderr: e.stderr ?? '' };
  }
}

describe('context7 auth enforcement', () => {
  it('exits with code 1 when MCP_CONTEXT7_AUTH_TOKEN is not set', async () => {
    const result = await runWorker({ MCP_CONTEXT7_AUTH_TOKEN: '' });
    expect(result.code).toBe(1);
    expect(result.stderr).toContain('MCP_CONTEXT7_AUTH_TOKEN is required');
  }, 10_000);
});
