/**
 * Atlassian worker credentials from `/tokens` (`0o600`, `:ro`): `site_url`/`email`/`api_token` required; key allowlists optional.
 * @module mcp-atlassian/auth
 */

import { withSetupGuidance, type CredentialFields, type Credentials } from '@speedwave/mcp-shared';
import type { AtlassianConfig } from './types.js';

export const ATLASSIAN_CREDENTIALS: CredentialFields = {
  required: ['site_url', 'email', 'api_token'],
  optional: ['jira_project_keys', 'confluence_space_keys'],
};

/**
 * Build the worker configuration from the credential values.
 * @param credentials - Values read from the tokens directory.
 */
export function atlassianConfig(credentials: Credentials): AtlassianConfig {
  const siteUrl = normalizeSiteUrl(credentials.site_url);
  if (!siteUrl) {
    throw new Error(
      withSetupGuidance("Atlassian 'site_url' must be an https://*.atlassian.net URL.")
    );
  }
  return {
    siteUrl,
    email: credentials.email,
    apiToken: credentials.api_token,
    jiraProjectKeys: parseKeys(credentials.jira_project_keys),
    confluenceSpaceKeys: parseKeys(credentials.confluence_space_keys),
  };
}

function normalizeSiteUrl(raw: string): string | null {
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    return null;
  }
  if (url.protocol !== 'https:') return null;
  const host = url.hostname.toLowerCase();
  if (!host.endsWith('.atlassian.net')) return null;
  if (url.username || url.password || (url.port && url.port !== '443')) return null;
  if (url.pathname !== '/') return null;
  return `https://${host}`;
}

function parseKeys(raw: string | undefined): string[] {
  const keys = (raw ?? '')
    .split(/[\s,]+/)
    .map((k) => k.trim().toUpperCase())
    .filter((k) => k.length > 0);
  return [...new Set(keys)];
}
