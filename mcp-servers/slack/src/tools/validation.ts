/**
 * Validation helpers re-exporting the shared Family-A wrapper.
 */

import {
  withResultValidation,
  notConfiguredMessage,
  clientIfConfigured,
  type GetClient,
  teachingToolResult,
  type ToolResult,
  type ToolsCallResult,
} from '@speedwave/mcp-shared';
import { UploadTransferError, formatSlackError, type SlackClients } from '../client.js';
import { InvalidParamError } from '../invalid-param.js';

export type { ToolResult };

/**
 * Gate: NOT_CONFIGURED when the access token file is missing.
 * @param getClient - Reads the credential files and returns the Slack client container
 */
export function withClients(getClient: GetClient<SlackClients>) {
  return <T>(handler: (c: SlackClients, p: T) => Promise<ToolResult>) =>
    async (params: T): Promise<ToolResult> => {
      const clients = await clientIfConfigured(getClient);
      return clients
        ? handler(clients, params)
        : {
            success: false,
            error: { code: 'NOT_CONFIGURED', message: notConfiguredMessage('Slack') },
          };
    };
}

/**
 * Wrap handler with parameter validation (pretty-printed JSON output).
 * @param handler - Tool handler function.
 */
export function withValidation<T>(
  handler: (params: T) => ToolResult | Promise<ToolResult>
): (params: Record<string, unknown>) => Promise<ToolsCallResult> {
  return withResultValidation(handler, 2);
}

/**
 * Failure result for a thrown error: a rejected parameter becomes a teaching error, a failed upload transfer keeps its own message under `UPLOAD_FAILED`, anything else a Slack-formatted failure under `code`.
 * @param code - Failure code of the tool for a non-parameter error.
 * @param error - The thrown value.
 */
export function failureResult(code: string, error: unknown): ToolResult {
  if (error instanceof InvalidParamError) {
    return teachingToolResult(error.teaching);
  }
  if (error instanceof UploadTransferError) {
    return { success: false, error: { code: 'UPLOAD_FAILED', message: error.message } };
  }
  return { success: false, error: { code, message: formatSlackError(error) } };
}
