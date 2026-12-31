/** Kind of an LLM configuration. */
export type ConfigurationKind =
  | 'anthropic_oauth'
  | 'anthropic_api_key'
  | 'local'
  | 'open_router'
  | 'chatgpt_oauth'
  | 'openai_api_key';

/** Group of a kind in the "add configuration" menu. */
export type KindGroup = 'subscription' | 'api_key' | 'own_server';

/** Status of an LLM configuration. */
export type ConfigurationStatus =
  'signed_in' | 'not_signed_in' | 'key_ok' | 'key_missing' | 'server_configured' | 'server_missing';

interface HarnessRef {
  slug: string;
  name: string;
}

/** An LLM configuration as the backend lists it. */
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

/** One kind of `list_llm_kinds`. */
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

/** Default pair of a project. */
export interface DefaultPair {
  harness: string;
  model?: string | null;
  configuration_id: string;
}

interface ModelUnavailable {
  reason: string;
  by_policy: boolean;
}

/** One model of a harness. */
export interface ModelChoice {
  model: string | null;
  configuration_id: string;
  configuration_name: string;
  saved_model?: string | null;
  unavailable: ModelUnavailable | null;
}

interface Unavailable {
  reason: string;
  accepts: ConfigurationKind[];
}

/** One harness of `list_llm_pairs`. */
export interface HarnessChoice {
  slug: string;
  name: string;
  experimental: boolean;
  models: ModelChoice[];
  unavailable: Unavailable | null;
}

/** Result of `get_chat_pair`. */
export interface ChatPair {
  state: 'running' | 'ended' | 'next_new_chat';
  session_id?: string | null;
  saved_model?: string | null;
  harness: string;
  model: string | null;
  configuration_id: string;
  context_tokens: number | null;
  configuration: ConfigurationView | null;
}

/** Result of `get_sign_in`. */
export type SignIn = 'signed_in' | 'signed_out' | 'unknown' | 'not_needed';

/** The `selection` argument of `start_chat` and `resume_conversation`. */
export interface ChatSelection {
  harness: string;
  model?: string | null;
  configuration_id: string;
  context_tokens?: number | null;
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

export const KIND_GROUP_HEADINGS: ReadonlyArray<{ group: KindGroup; heading: string }> = [
  { group: 'subscription', heading: 'Subscription' },
  { group: 'api_key', heading: 'API key' },
  { group: 'own_server', heading: 'Own server' },
];

/**
 * Name of a model in a list.
 * @param choice - the model.
 */
export function modelLabel(choice: Pick<ModelChoice, 'model' | 'saved_model'>): string {
  const accountDefault = choice.saved_model
    ? `account default (starts ${choice.saved_model}, saved in Claude Code)`
    : 'account default';
  return choice.model ?? accountDefault;
}
