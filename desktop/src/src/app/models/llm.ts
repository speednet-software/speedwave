import type { ConfigurationKind } from './llm-configuration';

/**
 * Frontend mirror of `speedwave_runtime::defaults::AnthropicModelInfo`,
 * returned by the `list_anthropic_models` Tauri command. Backend is the SSOT.
 */
export interface AnthropicModel {
  id: string;
  family: string;
  context_tokens: number;
  latest: boolean;
  premium: boolean;
  effort_levels: string[];
  default_effort: string | null;
}

export const DEFAULT_CONTEXT_TOKENS = 200_000;

/**
 * Frontend mirror of the Rust `DiscoveredModel` DTO returned by
 * `discover_llm_models` (Tauri command).
 */
export interface DiscoveredModel {
  id: string;
  context_tokens?: number;
}

/** Result of a `provider="local"` discovery probe. */
export interface DiscoverResult {
  models: DiscoveredModel[];
  messages_endpoint_ok?: boolean;
}

/**
 * Sentence for a connection test that passed.
 * @param models - the models the test found.
 */
export function connectionOkText(models: readonly DiscoveredModel[]): string {
  return `Connection OK, ${models.length} models.`;
}

/**
 * Provider kind discriminator (ADR-073). Mirror of Rust `LlmProviderKind`;
 * drift guarded by `llm_provider_kind_matches_ts_union`.
 */
export type LlmProviderKind = 'anthropic_oauth' | 'anthropic_api_key' | 'local' | 'open_router';

/**
 * Mirror of Rust `containers_cmd::ActiveProviderSummary` (`get_active_provider_summary`);
 * `effort_levels` is `defaults::EFFORT_LEVELS`, the effort slider order.
 */
export interface ActiveProviderSummary {
  provider_id: string;
  kind: LlmProviderKind;
  model: string | null;
  base_url: string | null;
  effort_levels: string[];
}

/**
 * True for either Anthropic-backed kind.
 * @param kind - Kind of an LLM configuration.
 */
export function isAnthropicKind(kind: ConfigurationKind): boolean {
  return kind === 'anthropic_oauth' || kind === 'anthropic_api_key';
}

/**
 * One aggregate bucket of the usage dashboard. Mirror of the Rust
 * `speedwave_runtime::usage::UsageBucket` returned by `get_llm_usage`.
 */
export interface UsageBucket {
  requests: number;
  failures: number;
  prompt_tokens: number;
  completion_tokens: number;
  cache_read: number;
  cache_write: number;
  cost_usd: number | null;
  throughput_completion_tokens: number;
  decode_latency_ms_sum: number;
}

/** Usage dashboard payload from `get_llm_usage` (ADR-073). */
export interface UsageSummary {
  days: Record<string, Record<string, UsageBucket>>;
  hours: Record<string, number[]>;
  totals: UsageBucket;
  skipped_lines: number;
}

/**
 * Cost provenance wire strings — mirror of Rust `usage_cost::CostSource`
 * (snake_case serde). Kept in sync by `cost_source_ts_union_matches_rust`.
 */
export type CostSourceKind =
  'catalog' | 'subscription' | 'free' | 'actual' | 'unknown' | 'deferred' | 'failed';

/**
 * Cost source that won't change on re-enrichment (mirror of Rust `CostSource::is_terminal`);
 * `'deferred'` and `''` are non-terminal.
 * @param src - cost provenance string from the sidecar
 */
export function isTerminalCostSource(src: CostSourceKind | ''): boolean {
  return src !== 'deferred' && src !== '';
}

/**
 * Final usage for one response from `get_usage_for_response` — the proxy SSOT
 * used to reconcile the chat footer. Mirror of Rust `usage::ResponseUsage`.
 */
export interface ResponseUsage {
  prompt_tokens: number;
  completion_tokens: number;
  cache_read: number;
  cache_write: number;
  cost_usd: number | null;
  cost_source: CostSourceKind | '';
}

/**
 * Format a context-token count as a short human label (`200k`, `1M`).
 * @param tokens - Token count from `AnthropicModel.context_tokens`.
 */
export function formatContextLabel(tokens: number): string {
  if (tokens >= 1_000_000) {
    const m = tokens / 1_000_000;
    return `${Number.isInteger(m) ? m : m.toFixed(1)}M`;
  }
  if (tokens >= 1_000) return `${Math.round(tokens / 1_000)}k`;
  return `${tokens}`;
}
