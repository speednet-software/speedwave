import type {
  ChatPair,
  ConfigurationKind,
  ConfigurationView,
  ShownPair,
  TabPairAnswer,
} from '../models/llm-configuration';

/**
 * Pair of a tab whose session runs on a configuration of `kind`.
 * @param kind - Kind of the configuration.
 * @param pair - Fields of the pair that differ.
 * @param configuration - Fields of the configuration that differ.
 */
export function makeChatPair(
  kind: ConfigurationKind,
  pair: Partial<ChatPair> = {},
  configuration: Partial<ConfigurationView> = {}
): ChatPair {
  const id = pair.configuration_id ?? kind;
  return {
    harness: 'claude-code',
    model: null,
    configuration_id: id,
    context_tokens: null,
    configuration: {
      id,
      kind,
      group: kind === 'local' ? 'own_server' : 'subscription',
      name: `name of ${id}`,
      base_url: kind === 'local' ? 'http://host.docker.internal:4000' : null,
      model: pair.model ?? null,
      context_tokens: null,
      has_api_key: false,
      has_custom_headers: false,
      status: 'server_configured',
      works_with: [],
      can_sign_in: kind === 'anthropic_oauth' || kind === 'chatgpt_oauth',
      ...configuration,
    },
    ...pair,
  };
}

/**
 * Answer of `get_chat_pair` for a tab whose session runs on a configuration of `kind`.
 * @param kind - Kind of the configuration.
 * @param pair - Fields of the pair that differ.
 * @param configuration - Fields of the configuration that differ.
 */
export function makeRunningPair(
  kind: ConfigurationKind,
  pair: Partial<ChatPair> = {},
  configuration: Partial<ConfigurationView> = {}
): TabPairAnswer {
  return { ...makeChatPair(kind, pair, configuration), state: 'running', session_id: null };
}

/**
 * Pair a tab shows on a configuration of `kind`.
 * @param kind - Kind of the configuration.
 * @param pair - Fields of the pair that differ.
 * @param configuration - Fields of the configuration that differ.
 */
export function makeShownPair(
  kind: ConfigurationKind,
  pair: Partial<ShownPair> = {},
  configuration: Partial<ConfigurationView> = {}
): ShownPair {
  return { ...makeChatPair(kind, pair, configuration), saved_model: pair.saved_model ?? null };
}
