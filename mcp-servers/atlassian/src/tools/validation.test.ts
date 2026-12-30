/**
 * Tests for the `withDomain` tool-handler wrapper.
 */

import { describe, it, expect, vi } from 'vitest';
import { withDomain } from './validation.js';
import type { AtlassianClient } from '../client.js';
import { ScopeError } from '../scope.js';
import { clientOf, unconfiguredClient } from './test-helpers.js';

const FAKE = {} as AtlassianClient;
const withDomainOf = (getClient = clientOf(FAKE)) =>
  withDomain(getClient, (client) => ({ client }));

describe('withDomain', () => {
  it('returns a not-configured error when the credentials are missing (handler never invoked)', async () => {
    const handler = vi.fn();
    const wrapped = withDomainOf(unconfiguredClient)(handler);
    const res = await wrapped({});
    expect(res.isError).toBe(true);
    expect(res.content[0].text).toMatch(/not configured|configure/i);
    expect(handler).not.toHaveBeenCalled();
  });

  it('passes the domain client built from the current client and the params to the handler', async () => {
    const wrapped = withDomainOf()(async (domain, p: { x: number }) => {
      expect(domain.client).toBe(FAKE);
      return { content: [{ type: 'text' as const, text: String(p.x) }] };
    });
    const res = await wrapped({ x: 7 });
    expect(res).toEqual({ content: [{ type: 'text', text: '7' }] });
  });

  it('turns a thrown Error into a sanitized error result', async () => {
    const wrapped = withDomainOf()(async () => {
      throw new Error('boom near ATATT3xLEAKEDtokenABCDEFGHIJ1234567890');
    });
    const res = await wrapped({});
    expect(res.isError).toBe(true);
    expect(res.content[0].text).toMatch(/REDACTED_ATLASSIAN_TOKEN/);
    expect(res.content[0].text).not.toMatch(/ATATT3xLEAKED/);
  });

  it('passes a ScopeError message through verbatim', async () => {
    const wrapped = withDomainOf()(async () => {
      throw new ScopeError("Jira project 'OTHER' is outside the allowed list (PROJ)");
    });
    const res = await wrapped({});
    expect(res.isError).toBe(true);
    expect(res.content[0].text).toContain('outside the allowed list (PROJ)');
  });
});
