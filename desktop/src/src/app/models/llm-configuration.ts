/** Kind wire values of `speedwave_llm_config::Kind` (serde renames). */
export type ConfigurationKind =
  | 'anthropic_oauth'
  | 'anthropic_api_key'
  | 'local'
  | 'open_router'
  | 'chatgpt_oauth'
  | 'openai_api_key';

/** Mirror of `speedwave_llm_config::KindGroup`: where a kind sits in the add menu. */
export type KindGroup = 'subscription' | 'api_key' | 'own_server';

/** Mirror of `speedwave_runtime::llm_configurations::ConfigurationStatus`. */
export type ConfigurationStatus =
  'signed_in' | 'not_signed_in' | 'key_ok' | 'key_missing' | 'server_configured' | 'server_missing';

/** Mirror of `llm_configurations::HarnessRef`. */
export interface HarnessRef {
  slug: string;
  name: string;
}

/** Mirror of `llm_configurations::ConfigurationView`; carries presence flags, never a key. */
export interface ConfigurationView {
  id: string;
  kind: ConfigurationKind;
  group: KindGroup;
  name: string;
  base_url: string | null;
  model: string | null;
  context_tokens: number | null;
  has_api_key: boolean;
  has_custom_headers: boolean;
  status: ConfigurationStatus;
  works_with: HarnessRef[];
  can_sign_in: boolean;
}

/** Result of `list_llm_configurations`. */
export interface ConfigurationList {
  configurations: ConfigurationView[];
  managed_by_policy: boolean;
}

/** One row of the add-configuration menu (`list_llm_kinds`). */
export interface KindOption {
  kind: ConfigurationKind;
  name: string;
  group: KindGroup;
  works_with: HarnessRef[];
  enabled: boolean;
  disabled_reason: string | null;
}

/** Result of adding, editing or removing a configuration. */
export interface LlmConfigurationChange {
  configuration: ConfigurationView | null;
  restage_error: string | null;
}

/** Mirror of `speedwave_llm_config::DefaultPair`. */
export interface DefaultPair {
  harness: string;
  model?: string | null;
  configuration_id: string;
}

/** One model of a harness and the configuration that serves it. */
export interface ModelChoice {
  model: string | null;
  configuration_id: string;
  configuration_name: string;
}

/** Why a harness cannot be picked and what would make it pickable. */
export interface Unavailable {
  reason: string;
  accepts: ConfigurationKind[];
}

/** A harness as the pickers list it (`list_llm_pairs`). */
export interface HarnessChoice {
  slug: string;
  name: string;
  experimental: boolean;
  models: ModelChoice[];
  unavailable: Unavailable | null;
}

/** Result of `get_chat_pair`: the pair a tab runs, or would start with. */
export interface ChatPair {
  harness: string;
  model: string | null;
  configuration_id: string;
  pinned: boolean;
  configuration: ConfigurationView | null;
}

/** The `selection` argument of `start_chat` and `resume_conversation`. */
export interface ChatSelection {
  harness: string;
  model: string | null;
  configuration_id: string;
}

/** The `configuration` argument of `add_llm_configuration`. */
export interface NewLlmConfiguration {
  kind: ConfigurationKind;
  name?: string | null;
  base_url?: string | null;
  model?: string | null;
  context_tokens?: number | null;
  api_key?: string | null;
  custom_headers?: string | null;
}

/** The `update` argument of `update_llm_configuration`. */
export interface LlmConfigurationUpdate {
  name?: string | null;
  base_url?: string | null;
  model?: string | null;
  context_tokens?: number | null;
  api_key?: string | null;
  clear_api_key: boolean;
  custom_headers?: string | null;
  clear_custom_headers: boolean;
}

/**
 * Kinds that sign in with a subscription instead of holding a key or an address.
 * @param kind - the configuration kind.
 * @returns whether the kind is a subscription.
 */
export function isSubscriptionKind(kind: ConfigurationKind): boolean {
  return kind === 'anthropic_oauth' || kind === 'chatgpt_oauth';
}

/** Order and headings of the add-configuration menu groups. */
export const KIND_GROUP_HEADINGS: ReadonlyArray<{ group: KindGroup; heading: string }> = [
  { group: 'subscription', heading: 'Subscription' },
  { group: 'api_key', heading: 'API key' },
  { group: 'own_server', heading: 'Own server' },
];
