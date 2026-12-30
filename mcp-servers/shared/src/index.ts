/**
 * Shared MCP infrastructure for Speedwave workers: reusable server components, security
 * utilities, and protocol handlers, eliminating duplication across MCP services.
 */

export type {
  JSONRPCRequest,
  JSONRPCNotification,
  JSONRPCResponse,
  JSONRPCError,
  InitializeRequest,
  InitializeResult,
  ClientCapabilities,
  ServerCapabilities,
  Tool,
  ToolAnnotations,
  ToolsListRequest,
  ToolsListResult,
  ToolsCallRequest,
  ToolsCallResult,
  Session,
  SSEEvent,
  ToolHandler,
  ToolHandlerContext,
  ToolDefinition,
  ProcessRequestResult,
} from './types.js';

export {
  JSONRPCErrorCode,
  SUPPORTED_PROTOCOL_VERSIONS,
  LATEST_PROTOCOL_VERSION,
  READ_ONLY_ANNOTATIONS,
  WORKSPACE_WRITE_ANNOTATIONS,
  WRITE_ANNOTATIONS,
  DESTRUCTIVE_ANNOTATIONS,
} from './types.js';

export {
  loadToken,
  loadTokenFile,
  loadPluginSettings,
  PLUGIN_SETTINGS_FILE,
  tokensDir,
  BASE_SAFE_ENV_KEYS,
  validateJSONRPCMessage,
  validateParams,
  validateSessionId,
  validateToolName,
  validateWorkerUrl,
  validateOrigin,
  HOST_GATEWAY_ALIAS,
} from './security.js';

export {
  withResultValidation,
  withClientValidation,
  withClientGetter,
  withDeclaredParams,
} from './tool-validation.js';
export type {
  ToolResult,
  ClientValidationOptions,
  ResultValidationOptions,
} from './tool-validation.js';

export { handleMCPPost, handleMCPDelete, readSessionId } from './transport.js';

export { SessionManager, sessionManager } from './session.js';
export type { SessionManagerOptions } from './session.js';

export { JSONRPCHandler, JSONRPCErrorBuilder } from './jsonrpc.js';
export type { JSONRPCHandlerOptions } from './jsonrpc.js';

export { SSEStream, createSSEStream, sendJSONResponse } from './sse.js';

export {
  createMCPServer,
  safeTokenCompare,
  textResult,
  jsonResult,
  errorResult,
} from './server.js';
export type { MCPServerAuth, MCPServerOptions, MCPServer } from './server.js';

export { bootWorker } from './boot.js';
export type {
  BootWorkerOptions,
  ClientBootOptions,
  CredentialsBootOptions,
  NotConfiguredPolicy,
} from './boot.js';

export type { CredentialFields, Credentials } from './credentials.js';

export { createClientGetter, clientIfConfigured, NotConfiguredError } from './client-getter.js';
export type { GetClient } from './client-getter.js';

export { TIMEOUTS } from './timeouts.js';

export { ts, describeError } from './logger.js';
export { sanitize } from './sanitizer.js';

export { notConfiguredMessage, withSetupGuidance } from './errors.js';

export {
  buildTeachingMessage,
  teachingErrorResult,
  teachingToolResult,
  clampPageSize,
  missingParamResult,
  MAX_RECEIVED_LENGTH,
} from './teaching-errors.js';
export type { TeachingErrorParams } from './teaching-errors.js';

export { normalizeNumericId, normalizeNumericIdParams } from './numeric-id.js';
export type {
  NumericIdError,
  NumericIdResult,
  NumericIdOptions,
  NumericIdParamsResult,
} from './numeric-id.js';

export { META_KEYS, metaValue } from './meta-keys.js';
export type { MetaKey } from './meta-keys.js';

export { retryAsync } from './retry.js';
export type { RetryOptions } from './retry.js';

export { writeRestrictedSecret } from './restricted-write.js';

export {
  OAuthRefreshError,
  readJwtExp,
  accessTokenExpiresWithin,
  PROACTIVE_REFRESH_SECONDS,
} from './oauth-client.js';
export type { OAuthRefreshCode } from './oauth-client.js';

export { authedRequest, authedSdkCall, RefreshLock } from './oauth-authed-request.js';
export type {
  AuthedRefreshContext,
  AuthedRequestOptions,
  AuthedSdkCallOptions,
  AuthedTokenState,
} from './oauth-authed-request.js';

export {
  ConnectionStatusTracker,
  makeStandardHealthCheck,
  backgroundConnectionTest,
  DEFAULT_WARMUP_MS,
} from './health-status.js';
export type { ConnectionStatus, HealthStatus } from './health-status.js';

export { memoizedPromise } from './promise-memo.js';
export type { MemoizedPromiseOptions } from './promise-memo.js';

export { classifyConnectionError } from './connection-test.js';
export type { ConnectionTestResult, ConnectionErrorType } from './connection-test.js';

export {
  readWorkspaceFile,
  resolveWorkspaceFile,
  workspaceRoot,
  WorkspaceFileError,
} from './workspace-file.js';
export type { WorkspaceFile, WorkspaceFileErrorKind } from './workspace-file.js';
export {
  MAX_WORKSPACE_FILES,
  WorkspaceFileListError,
  openWorkspaceFile,
  resolveWorkspaceFileList,
  sanitizeFilename,
  writeWorkspaceDownload,
} from './workspace-transfer.js';
