/**
 * Context7 REST API client for `https://context7.com/api/v2/*`. Anonymous mode: per-IP rate limit (~200/day).
 * @module mcp-context7/client
 */

import { request, Dispatcher } from 'undici';
import type { CredentialFields, Credentials } from '@speedwave/mcp-shared';
import {
  BASE_URL,
  MAX_OUTPUT_TOKENS,
  MAX_RESPONSE_BYTES,
  MAX_SEARCH_RESULTS,
  MIN_OUTPUT_TOKENS,
  REQUEST_TIMEOUT_MS,
  SERVER_VERSION,
} from './consts.js';
import { Context7CallResult, Context7Library, QuotaTier, SearchResponse } from './types.js';

/** Construction options for {@link Context7Client}. */
export interface Context7ClientOptions {
  /** Optional Context7 API key (`ctx7sk_…`). Falsy = anonymous mode. */
  apiKey?: string;
  /** Override the base URL (tests). */
  baseUrl?: string;
  /** Custom undici dispatcher (mocked in tests). */
  dispatcher?: Dispatcher;
}

/** Typed error thrown for non-retryable Context7 failures. */
export class Context7Error extends Error {
  /** HTTP status from Context7 (0 when no response). */
  readonly status: number;
  /** Quota tier reported by the server (when available). */
  readonly tier: QuotaTier;
  /** Whether {@link Context7Client} should retry transparently. */
  readonly retryable: boolean;

  /**
   * Build a typed Context7 error with HTTP status and quota tier preserved.
   * @param message - Human-readable error message
   * @param status - HTTP status code (0 when no response)
   * @param tier - Quota tier reported by the server
   * @param retryable - Whether the client should retry the call
   */
  constructor(message: string, status: number, tier: QuotaTier, retryable: boolean) {
    super(message);
    this.name = 'Context7Error';
    this.status = status;
    this.tier = tier;
    this.retryable = retryable;
  }
}

export const CONTEXT7_CREDENTIALS: CredentialFields = { required: [], optional: ['api_key'] };

/** Retryable transient statuses (5xx). */
const RETRY_STATUS = new Set([500, 502, 503, 504]);

/** Total retry attempts after the initial call. */
const MAX_RETRIES = 3;

/** Base for exponential backoff. */
const RETRY_BASE_DELAY_MS = 1_000;

/**
 * Builds the Context7 client from the credential values.
 * @param credentials - Values read for {@link CONTEXT7_CREDENTIALS}
 */
export function createContext7Client(credentials: Credentials): Context7Client {
  return new Context7Client({ apiKey: credentials.api_key });
}

/**
 * Message of a failed tool call.
 * @param error - Anything thrown while reading the credentials or calling Context7
 */
export function formatContext7Error(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/**
 * REST client wrapping Context7's search and context endpoints.
 */
export class Context7Client {
  private readonly apiKey: string | undefined;
  private readonly baseUrl: string;
  private readonly dispatcher: Dispatcher | undefined;

  /**
   * Create a client with optional API key and dispatcher overrides.
   * @param opts - Client construction options
   */
  constructor(opts: Context7ClientOptions = {}) {
    this.apiKey = opts.apiKey?.trim() || undefined;
    this.baseUrl = opts.baseUrl ?? BASE_URL;
    this.dispatcher = opts.dispatcher;
  }

  /** Whether the client is operating in anonymous (no-key) mode. */
  get anonymous(): boolean {
    return this.apiKey === undefined;
  }

  /**
   * Resolve a free-text `libraryName` to Context7 IDs, ranked by `query` intent.
   * @param libraryName - Free-text library name
   * @param query - User intent used to rank results
   * @returns Top-N libraries plus the reported quota tier
   */
  async searchLibraries(
    libraryName: string,
    query: string
  ): Promise<Context7CallResult<Context7Library[]>> {
    if (!libraryName.trim()) {
      throw new Context7Error('libraryName must not be empty', 0, 'unknown', false);
    }
    if (!query.trim()) {
      throw new Context7Error('query must not be empty', 0, 'unknown', false);
    }
    const url = `${this.baseUrl}/libs/search?libraryName=${encodeURIComponent(
      libraryName
    )}&query=${encodeURIComponent(query)}`;
    const { data, tier } = await this.fetchJSON<SearchResponse>(url);
    const results = Array.isArray(data.results) ? data.results.slice(0, MAX_SEARCH_RESULTS) : [];
    return { data: results, tier };
  }

  /**
   * Fetch docs for a known `libraryId`; `tokens` is clamped to {@link MIN_OUTPUT_TOKENS}..{@link MAX_OUTPUT_TOKENS}.
   * @param libraryId - Known Context7 library ID
   * @param query - User question
   * @param tokens - Requested output token cap
   * @returns Plain-text documentation block plus the reported quota tier
   */
  async getContext(
    libraryId: string,
    query: string,
    tokens: number
  ): Promise<Context7CallResult<string>> {
    if (!libraryId.trim()) {
      throw new Context7Error('libraryId must not be empty', 0, 'unknown', false);
    }
    if (!query.trim()) {
      throw new Context7Error('query must not be empty', 0, 'unknown', false);
    }
    const clamped = clampTokens(tokens);
    const url = `${this.baseUrl}/context?libraryId=${encodeURIComponent(
      libraryId
    )}&query=${encodeURIComponent(query)}&tokens=${clamped}`;
    return this.fetchText(url);
  }

  /**
   * GET + JSON parse with retry, `url` must be on `this.baseUrl`; caller validates schema.
   * @param url - Fully constructed request URL
   */
  private async fetchJSON<T>(url: string): Promise<Context7CallResult<T>> {
    const { body, tier } = await this.fetchRaw(url, 'application/json');
    let data: unknown;
    try {
      data = JSON.parse(body);
    } catch {
      throw new Context7Error('Context7 returned non-JSON response', 0, tier, false);
    }
    return { data: data as T, tier };
  }

  /**
   * GET + return body as plain text (used for `/context` which returns text/plain).
   * @param url - Fully constructed request URL
   */
  private async fetchText(url: string): Promise<Context7CallResult<string>> {
    const { body, tier } = await this.fetchRaw(url, 'text/plain');
    return { data: body, tier };
  }

  /**
   * Core fetch with retry, error mapping, and tier extraction.
   * @param url - Fully constructed request URL
   * @param accept - `Accept` header value
   */
  private async fetchRaw(url: string, accept: string): Promise<{ body: string; tier: QuotaTier }> {
    const headers: Record<string, string> = {
      Accept: accept,
      'User-Agent': `Speedwave-Context7/${SERVER_VERSION}`,
    };
    if (this.apiKey) {
      headers.Authorization = `Bearer ${this.apiKey}`;
    }

    let lastError: Context7Error | undefined;
    for (let attempt = 0; attempt <= MAX_RETRIES; attempt++) {
      try {
        const response = await request(url, {
          method: 'GET',
          headers,
          dispatcher: this.dispatcher,
          bodyTimeout: REQUEST_TIMEOUT_MS,
          headersTimeout: REQUEST_TIMEOUT_MS,
        });
        const tier = headerToTier(response.headers['context7-quota-tier']);
        const body = await readBodyLimited(response.body, MAX_RESPONSE_BYTES, tier);
        const status = response.statusCode;

        if (status === 200) {
          return { body, tier };
        }
        throw mapErrorStatus(status, body, response.headers, tier, !!this.apiKey);
      } catch (e) {
        if (e instanceof Context7Error) {
          if (!e.retryable || attempt === MAX_RETRIES) throw e;
          lastError = e;
        } else {
          const network = new Context7Error(
            `Context7 request failed: ${(e as Error).message}`,
            0,
            'unknown',
            true
          );
          if (attempt === MAX_RETRIES) throw network;
          lastError = network;
        }
      }
      await sleep(RETRY_BASE_DELAY_MS * 2 ** attempt);
    }
    /* c8 ignore next */
    throw lastError ?? new Context7Error('Context7 retries exhausted', 0, 'unknown', true);
  }
}

/**
 * Map a Context7 HTTP status + body/headers/tier to a typed {@link Context7Error}.
 * @param status - HTTP status from Context7
 * @param body - Response body (already read)
 * @param headers - Response headers (used for `ratelimit-reset`)
 * @param tier - Quota tier extracted from the response
 * @param hasApiKey - Whether the client had an API key configured
 */
function mapErrorStatus(
  status: number,
  body: string,
  headers: Record<string, string | string[] | undefined>,
  tier: QuotaTier,
  hasApiKey: boolean
): Context7Error {
  const bodyMsg = extractMessage(body);

  if (status === 202) {
    return new Context7Error(
      'Library indexing in progress — call this tool again in a moment.',
      status,
      tier,
      false
    );
  }
  if (status >= 300 && status < 400) {
    return new Context7Error(
      `Unexpected redirect (HTTP ${status}) — Context7 redirects are not followed`,
      status,
      tier,
      false
    );
  }
  if (status === 400) {
    return new Context7Error(`Bad request: ${bodyMsg}`, status, tier, false);
  }
  if (status === 401) {
    return new Context7Error(
      "Invalid API key (expected prefix 'ctx7sk_'). Remove the key in Settings → Integrations → Context7 to fall back to anonymous mode.",
      status,
      tier,
      false
    );
  }
  if (status === 403) {
    return new Context7Error(
      `Forbidden: ${bodyMsg} (private repo or quota tier mismatch?)`,
      status,
      tier,
      false
    );
  }
  if (status === 404) {
    return new Context7Error(
      'Library not found. Call resolveLibraryId first.',
      status,
      tier,
      false
    );
  }
  if (status === 422) {
    return new Context7Error(
      `Unprocessable entity: ${bodyMsg} (likely malformed libraryId).`,
      status,
      tier,
      false
    );
  }
  if (status === 429) {
    const reset = parseResetHeader(headers['ratelimit-reset']);
    const suffix = hasApiKey
      ? 'Upgrade your plan at https://context7.com/plans for higher limits.'
      : 'Add an API key at https://context7.com/dashboard for higher limits.';
    return new Context7Error(
      `Rate limit exceeded. Tier: ${tier}. ${reset ? `Resets at ${reset}. ` : ''}${suffix}`,
      status,
      tier,
      false
    );
  }
  if (RETRY_STATUS.has(status)) {
    return new Context7Error(
      `Context7 transient error (HTTP ${status}): ${bodyMsg}`,
      status,
      tier,
      true
    );
  }
  return new Context7Error(`Context7 returned status ${status}: ${bodyMsg}`, status, tier, false);
}

/**
 * Extract a human-readable message from a Context7 error body, falling back to the
 * truncated raw body when not JSON.
 * @param body - Raw response body
 */
function extractMessage(body: string): string {
  if (!body) return '(empty body)';
  try {
    const parsed = JSON.parse(body) as { message?: string };
    if (parsed && typeof parsed.message === 'string' && parsed.message.length > 0) {
      return parsed.message;
    }
  } catch {}
  return body.length > 200 ? `${body.slice(0, 200)}…` : body;
}

/**
 * Parse Context7's `ratelimit-reset` header (Unix seconds); returns an ISO date
 * or `null` when missing/invalid.
 * @param raw - Header value (string, array, or undefined)
 */
function parseResetHeader(raw: string | string[] | undefined): string | null {
  const v = Array.isArray(raw) ? raw[0] : raw;
  if (!v) return null;
  const ts = Number(v);
  if (!Number.isFinite(ts) || ts <= 0) return null;
  return new Date(ts * 1000).toISOString();
}

/**
 * Map the `context7-quota-tier` header to our typed tier enum, defaulting to
 * `"unknown"` when missing or unrecognised.
 * @param raw - Header value (string, array, or undefined)
 */
function headerToTier(raw: string | string[] | undefined): QuotaTier {
  const v = (Array.isArray(raw) ? raw[0] : raw)?.toLowerCase();
  if (v === 'anonymous' || v === 'free' || v === 'pro' || v === 'enterprise') return v;
  return 'unknown';
}

/**
 * Clamp the `tokens` parameter to Context7's accepted range and our cap.
 * @param tokens - Requested token cap
 */
export function clampTokens(tokens: number): number {
  if (!Number.isFinite(tokens) || tokens <= 0) return MIN_OUTPUT_TOKENS;
  return Math.max(MIN_OUTPUT_TOKENS, Math.min(MAX_OUTPUT_TOKENS, Math.floor(tokens)));
}

/**
 * Sleep for `ms` milliseconds — used by the retry loop.
 * @param ms - Duration in milliseconds
 */
function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/**
 * Drain a response body to a string, throwing if it would exceed `maxBytes`; `tier` is attached to the error.
 * @param body - Undici response body (async iterable of chunks)
 * @param maxBytes - Upper bound on total bytes
 * @param tier - Quota tier to attach to the error
 */
async function readBodyLimited(
  body: Dispatcher.ResponseData['body'],
  maxBytes: number,
  tier: QuotaTier
): Promise<string> {
  const chunks: Buffer[] = [];
  let total = 0;
  for await (const chunk of body) {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    total += buf.length;
    if (total > maxBytes) {
      body.destroy();
      throw new Context7Error(`Context7 response exceeded ${maxBytes} bytes`, 0, tier, false);
    }
    chunks.push(buf);
  }
  return Buffer.concat(chunks).toString('utf-8');
}
