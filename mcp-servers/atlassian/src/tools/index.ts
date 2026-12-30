/**
 * Atlassian tools aggregator, 41 tools: Jira issues/comments/projects/Agile, Confluence pages.
 * @module mcp-atlassian/tools
 */

import type { GetClient, ToolDefinition } from '@speedwave/mcp-shared';
import type { AtlassianClient } from '../client.js';
import { createJiraIssueTools } from './jira-issue-tools.js';
import { createJiraCommentTools } from './jira-comment-tools.js';
import { createJiraProjectTools } from './jira-project-tools.js';
import { createJiraAgileTools } from './jira-agile-tools.js';
import { createConfluenceSpaceTools } from './confluence-space-tools.js';
import { createConfluencePageTools } from './confluence-page-tools.js';
import { createConfluenceContentTools } from './confluence-content-tools.js';

/**
 * Build the full list of Atlassian tool definitions.
 * @param getClient - Reads the credential files and returns the current Atlassian client.
 */
export function createToolDefinitions(getClient: GetClient<AtlassianClient>): ToolDefinition[] {
  return [
    ...createJiraIssueTools(getClient),
    ...createJiraCommentTools(getClient),
    ...createJiraProjectTools(getClient),
    ...createJiraAgileTools(getClient),
    ...createConfluenceSpaceTools(getClient),
    ...createConfluencePageTools(getClient),
    ...createConfluenceContentTools(getClient),
  ];
}

export { createJiraIssueTools } from './jira-issue-tools.js';
export { createJiraCommentTools } from './jira-comment-tools.js';
export { createJiraProjectTools } from './jira-project-tools.js';
export { createJiraAgileTools } from './jira-agile-tools.js';
export { createConfluenceSpaceTools } from './confluence-space-tools.js';
export { createConfluencePageTools } from './confluence-page-tools.js';
export { createConfluenceContentTools } from './confluence-content-tools.js';
