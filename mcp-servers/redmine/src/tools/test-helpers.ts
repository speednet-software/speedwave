import { expect } from 'vitest';
import {
  NotConfiguredError,
  type GetClient,
  type Tool,
  type ToolsCallResult,
} from '@speedwave/mcp-shared';
import type { RedmineClient } from '../client.js';

/**
 * Parses a JSON tool result and asserts every emitted top-level key is declared in `tool.outputSchema`.
 * @param tool - Tool whose outputSchema is the result contract.
 * @param result - Successful tool call result carrying a JSON text payload.
 * @returns The parsed payload for further assertions.
 */
export function expectEmittedKeysDeclared(
  tool: Tool,
  result: ToolsCallResult
): Record<string, unknown> {
  expect(result.isError).toBeUndefined();
  const text = (result.content[0] as { text: string }).text;
  const emitted = JSON.parse(text) as Record<string, unknown>;
  const declared = Object.keys(tool.outputSchema!.properties as Record<string, unknown>);
  expect(declared).toEqual(expect.arrayContaining(Object.keys(emitted)));
  return emitted;
}

/**
 * A getter that returns the given mock client.
 * @param mock - Mock standing in for the client
 */
export function clientOf(mock: unknown): GetClient<RedmineClient> {
  return async () => mock as RedmineClient;
}

/** A getter whose credential files are missing. */
export async function unconfiguredClient(): Promise<RedmineClient> {
  throw new NotConfiguredError('Redmine');
}
