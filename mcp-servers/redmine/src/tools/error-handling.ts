/** Shared Redmine tool-handler wrappers: error formatting and target-project resolution. */

import {
  errorResult,
  teachingErrorResult,
  withClientGetter,
  type GetClient,
  type ToolsCallResult,
} from '@speedwave/mcp-shared';
import { RedmineClient, type ErrorContext } from '../client.js';
import { TOOL_NAMES } from '../tool-names.js';

/**
 * Wrap a tool handler with client lookup and Redmine error formatting.
 * @param getClient - Returns the current Redmine client.
 * @param handler - Tool handler that receives the client.
 */
export function withClient<T>(
  getClient: GetClient<RedmineClient>,
  handler: (client: RedmineClient, params: T) => Promise<ToolsCallResult>
): (params: T) => Promise<ToolsCallResult> {
  return withClientGetter(getClient, handler, {
    formatError: (error) => RedmineClient.formatError(error),
  });
}

/**
 * Run a handler against the target project.
 * @param client - Redmine client.
 * @param projectId - The caller's project_id.
 * @param fn - Handler body.
 * @param missingProjectStep - Next step taught when no project is available.
 */
export async function withTargetProject(
  client: RedmineClient,
  projectId: string | number | undefined,
  fn: (target: string | number) => Promise<ToolsCallResult>,
  missingProjectStep = 'No default project is configured, so pass project_id explicitly.'
): Promise<ToolsCallResult> {
  let result: ToolsCallResult;
  let target: string | number | null = projectId ?? null;
  try {
    if (!target) {
      target = await client.getProjectScopeId();
    }
    if (target) {
      const resolved = target;
      result = await withRedmineErrors({ project_id: resolved }, () => fn(resolved));
    } else {
      result = teachingErrorResult({
        paramName: 'project_id',
        received: projectId,
        correctValueTool: TOOL_NAMES.LIST_PROJECT_IDS,
        nextStep: missingProjectStep,
      });
    }
  } catch (error) {
    result = errorResult(
      RedmineClient.formatError(error, { project_id: client.getProjectScope() ?? '' })
    );
  }
  return result;
}

/**
 * Run a Redmine tool handler body, converting a thrown error into a formatted errorResult; `context` surfaces the attempted resource identifier(s).
 * @param context - Attempted resource identifier(s) surfaced in the error message.
 * @param fn - Handler body; its resolved value is returned as-is on success.
 */
export async function withRedmineErrors(
  context: ErrorContext | undefined,
  fn: () => Promise<ToolsCallResult>
): Promise<ToolsCallResult> {
  try {
    return await fn();
  } catch (error) {
    return errorResult(RedmineClient.formatError(error, context));
  }
}
