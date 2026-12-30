/**
 * GitHub Tools Aggregator: exports the GitHub tool definitions via factory functions.
 */

import { ToolDefinition, withDeclaredParams, type GetClient } from '@speedwave/mcp-shared';
import { GitHubClient } from '../client.js';
import { withNumericForgiveness, withOwnerRepoForgiveness } from './validation.js';
import { createRepoTools } from './repo-tools.js';
import { createPrTools } from './pr-tools.js';
import { createPrReviewTools } from './pr-review-tools.js';
import { createBranchTools } from './branch-tools.js';
import { createCommitTools } from './commit-tools.js';
import { createRepositoryTools } from './repository-tools.js';
import { createActionsTools } from './actions-tools.js';
import { createIssueTools } from './issue-tools.js';
import { createLabelTools } from './label-tools.js';
import { createReleaseTools } from './release-tools.js';
import { createUserTools } from './user-tools.js';

/**
 * Builds the full list of GitHub tool definitions.
 * @param getClient - Reads the token file and returns the current GitHub client
 */
export function createToolDefinitions(getClient: GetClient<GitHubClient>): ToolDefinition[] {
  return [
    ...createUserTools(getClient),
    ...createRepoTools(getClient),
    ...createPrTools(getClient),
    ...createPrReviewTools(getClient),
    ...createBranchTools(getClient),
    ...createCommitTools(getClient),
    ...createRepositoryTools(getClient),
    ...createActionsTools(getClient),
    ...createIssueTools(getClient),
    ...createLabelTools(getClient),
    ...createReleaseTools(getClient),
  ].map(guardDeclaredParams);
}

/**
 * Wraps a definition so undeclared and missing required arguments are rejected before numeric-id
 * coercion and the handler run; a combined `owner/repo` is split first so `owner` can stay required.
 * @param def - The tool definition to wrap
 */
function guardDeclaredParams(def: ToolDefinition): ToolDefinition {
  const forgiving = withNumericForgiveness(def);
  return withOwnerRepoForgiveness({
    tool: forgiving.tool,
    handler: withDeclaredParams(forgiving.tool, forgiving.handler),
  });
}

export { createRepoTools } from './repo-tools.js';
export { createPrTools } from './pr-tools.js';
export { createPrReviewTools } from './pr-review-tools.js';
export { createBranchTools } from './branch-tools.js';
export { createCommitTools } from './commit-tools.js';
export { createRepositoryTools } from './repository-tools.js';
export { createActionsTools } from './actions-tools.js';
export { createIssueTools } from './issue-tools.js';
export { createLabelTools } from './label-tools.js';
export { createReleaseTools } from './release-tools.js';
export { createUserTools } from './user-tools.js';
