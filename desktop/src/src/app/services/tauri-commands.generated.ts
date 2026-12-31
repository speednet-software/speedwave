type CommandArgs = Record<string, unknown> | number[] | ArrayBuffer | Uint8Array;

interface CommandOptions {
  headers: Headers | Record<string, string>;
}

type CommandRest = [args?: CommandArgs, options?: CommandOptions];

interface TauriInvoker {
  invoke<T = unknown>(cmd: string, args?: CommandArgs, options?: CommandOptions): Promise<T>;
}

export type CommandName =
  | 'check_runtime'
  | 'init_vm'
  | 'create_project'
  | 'link_cli'
  | 'run_system_check'
  | 'is_setup_complete'
  | 'build_images'
  | 'start_containers'
  | 'retry_bundle_reconcile'
  | 'check_containers_running'
  | 'factory_reset'
  | 'get_llm_config'
  | 'get_active_provider_summary'
  | 'get_default_base_url'
  | 'get_openrouter_default_model'
  | 'list_anthropic_models'
  | 'update_llm_config'
  | 'set_llm_provider_key'
  | 'set_provider_model'
  | 'clear_active_llm_provider'
  | 'get_secret_store_status'
  | 'reset_secret_store'
  | 'get_access_settings'
  | 'set_read_only_mode'
  | 'get_integration_access'
  | 'set_integration_access_mode'
  | 'get_effort_pin'
  | 'set_effort_pin'
  | 'get_model_hint'
  | 'get_model_pin'
  | 'set_model_pin'
  | 'clear_model_pin'
  | 'restore_model_pin'
  | 'list_model_picker'
  | 'get_telemetry_config'
  | 'update_telemetry_config'
  | 'probe_otlp_endpoint'
  | 'get_security_policy'
  | 'list_security_policy_templates'
  | 'list_pii_rules'
  | 'update_security_policy'
  | 'discover_llm_models'
  | 'list_llm_configurations'
  | 'list_llm_kinds'
  | 'add_llm_configuration'
  | 'update_llm_configuration'
  | 'remove_llm_configuration'
  | 'test_llm_configuration'
  | 'get_llm_sign_in_command'
  | 'sign_out_of_llm_configuration'
  | 'get_default_llm_pair'
  | 'set_default_llm_pair'
  | 'list_llm_pairs'
  | 'get_chat_pair'
  | 'get_llm_usage'
  | 'get_usage_for_response'
  | 'get_conversation_cost'
  | 'save_api_key'
  | 'delete_api_key'
  | 'get_auth_status'
  | 'anthropic_logout'
  | 'start_oauth_login'
  | 'open_url'
  | 'get_platform'
  | 'get_auth_command'
  | 'start_chat'
  | 'send_message'
  | 'save_pasted_image'
  | 'begin_paste_upload'
  | 'append_paste_upload'
  | 'finish_paste_upload'
  | 'discard_paste'
  | 'submit_question_answer'
  | 'stop_chat'
  | 'close_chat_tab'
  | 'reset_chat_tabs'
  | 'save_open_cards'
  | 'load_open_cards'
  | 'get_chat_session_info'
  | 'switch_chat_model'
  | 'apply_chat_effort'
  | 'get_plan_usage'
  | 'get_context_usage'
  | 'tab_owning_transcript'
  | 'retry_last_turn'
  | 'queue_message'
  | 'cancel_queued_message'
  | 'list_audio_sources'
  | 'start_transcription'
  | 'stop_transcription'
  | 'pause_transcription'
  | 'resume_transcription'
  | 'subscribe_transcript'
  | 'list_transcripts'
  | 'get_transcript'
  | 'delete_transcript'
  | 'get_transcript_markdown'
  | 'rename_transcript'
  | 'rename_speaker'
  | 'transcribe_transcript'
  | 'postpone_transcription'
  | 'import_transcription'
  | 'export_transcript'
  | 'reveal_transcript_audio'
  | 'transcript_audio_clip'
  | 'transcript_playable_secs'
  | 'recommended_transcription_model'
  | 'list_transcription_models'
  | 'download_transcription_model'
  | 'delete_transcription_model'
  | 'get_harness_info'
  | 'list_conversations'
  | 'get_conversation'
  | 'delete_conversation'
  | 'get_project_memory'
  | 'resume_conversation'
  | 'list_projects'
  | 'set_default_project'
  | 'reorder_projects'
  | 'add_project'
  | 'remove_project'
  | 'get_system_health'
  | 'restart_service'
  | 'stop_service'
  | 'start_project'
  | 'stop_project'
  | 'restart_project'
  | 'get_all_logs'
  | 'list_available_ides'
  | 'select_ide'
  | 'disconnect_ide'
  | 'get_selected_ide'
  | 'plugin_bridge_get_credentials'
  | 'plugin_bridge_get_status'
  | 'check_for_update'
  | 'install_update_and_reconcile'
  | 'get_update_settings'
  | 'set_update_settings'
  | 'get_bundle_reconcile_state'
  | 'get_feature_flags'
  | 'set_feature_flag'
  | 'get_transcript_prompts'
  | 'set_transcript_prompts'
  | 'export_diagnostics'
  | 'get_integrations'
  | 'set_integration_enabled'
  | 'browser_status'
  | 'browser_pairing_start'
  | 'browser_pairing_confirm'
  | 'browser_pairing_revoke'
  | 'browser_session_open'
  | 'browser_session_end'
  | 'browser_session_stop'
  | 'browser_settings'
  | 'set_browser_settings'
  | 'get_git_repositories'
  | 'add_git_repository'
  | 'remove_git_repository'
  | 'test_gitlab_connection'
  | 'set_os_integration_enabled'
  | 'validate_os_integrations_on_startup'
  | 'save_integration_credentials'
  | 'save_redmine_mappings'
  | 'delete_integration_credentials'
  | 'get_pending_changes'
  | 'apply_pending_changes'
  | 'start_sharepoint_oauth'
  | 'cancel_sharepoint_oauth'
  | 'start_github_oauth'
  | 'cancel_github_oauth'
  | 'start_plugin_oauth'
  | 'cancel_plugin_oauth'
  | 'start_slack_oauth'
  | 'cancel_slack_oauth'
  | 'get_slack_features'
  | 'get_slack_message_footer'
  | 'set_slack_message_footer'
  | 'validate_redmine_credentials'
  | 'fetch_redmine_enumerations'
  | 'get_plugins'
  | 'peek_plugin_manifest'
  | 'install_plugin'
  | 'remove_plugin'
  | 'set_plugin_enabled'
  | 'save_plugin_credentials'
  | 'delete_plugin_credentials'
  | 'delete_plugin_credential_field'
  | 'plugin_save_settings'
  | 'plugin_load_settings'
  | 'list_slash_commands'
  | 'invalidate_slash_cache'
  | 'get_git_branch'
  | 'open_files_folders_pane'
  | 'detect_cloudstorage_path'
  | 'request_microphone_permission'
  | 'microphone_permission_status'
  | 'open_microphone_pane'
  | 'open_audio_capture_pane'
  | 'get_notification_settings'
  | 'set_notification_prefs'
  | 'get_keep_awake'
  | 'set_keep_awake'
  | 'request_notification_permission'
  | 'open_notification_settings'
  | 'e2e_chat_spawn'
  | 'e2e_last_applied_effort'
  | 'e2e_restart_app';

export function checkRuntime<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('check_runtime', ...rest);
}

export function initVm<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('init_vm', ...rest);
}

export function createProject<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('create_project', ...rest);
}

export function linkCli<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('link_cli', ...rest);
}

export function runSystemCheck<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('run_system_check', ...rest);
}

export function isSetupComplete<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('is_setup_complete', ...rest);
}

export function buildImages<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('build_images', ...rest);
}

export function startContainers<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('start_containers', ...rest);
}

export function retryBundleReconcile<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('retry_bundle_reconcile', ...rest);
}

export function checkContainersRunning<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('check_containers_running', ...rest);
}

export function factoryReset<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('factory_reset', ...rest);
}

export function getLlmConfig<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_llm_config', ...rest);
}

export function getActiveProviderSummary<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_active_provider_summary', ...rest);
}

export function getDefaultBaseUrl<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_default_base_url', ...rest);
}

export function getOpenrouterDefaultModel<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_openrouter_default_model', ...rest);
}

export function listAnthropicModels<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('list_anthropic_models', ...rest);
}

export function updateLlmConfig<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('update_llm_config', ...rest);
}

export function setLlmProviderKey<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('set_llm_provider_key', ...rest);
}

export function setProviderModel<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('set_provider_model', ...rest);
}

export function clearActiveLlmProvider<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('clear_active_llm_provider', ...rest);
}

export function getSecretStoreStatus<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_secret_store_status', ...rest);
}

export function resetSecretStore<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('reset_secret_store', ...rest);
}

export function getAccessSettings<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_access_settings', ...rest);
}

export function setReadOnlyMode<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('set_read_only_mode', ...rest);
}

export function getIntegrationAccess<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_integration_access', ...rest);
}

export function setIntegrationAccessMode<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('set_integration_access_mode', ...rest);
}

export function getEffortPin<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_effort_pin', ...rest);
}

export function setEffortPin<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('set_effort_pin', ...rest);
}

export function getModelHint<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_model_hint', ...rest);
}

export function getModelPin<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_model_pin', ...rest);
}

export function setModelPin<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('set_model_pin', ...rest);
}

export function clearModelPin<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('clear_model_pin', ...rest);
}

export function restoreModelPin<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('restore_model_pin', ...rest);
}

export function listModelPicker<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('list_model_picker', ...rest);
}

export function getTelemetryConfig<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_telemetry_config', ...rest);
}

export function updateTelemetryConfig<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('update_telemetry_config', ...rest);
}

export function probeOtlpEndpoint<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('probe_otlp_endpoint', ...rest);
}

export function getSecurityPolicy<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_security_policy', ...rest);
}

export function listSecurityPolicyTemplates<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('list_security_policy_templates', ...rest);
}

export function listPiiRules<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('list_pii_rules', ...rest);
}

export function updateSecurityPolicy<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('update_security_policy', ...rest);
}

export function discoverLlmModels<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('discover_llm_models', ...rest);
}

export function listLlmConfigurations<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('list_llm_configurations', ...rest);
}

export function listLlmKinds<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('list_llm_kinds', ...rest);
}

export function addLlmConfiguration<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('add_llm_configuration', ...rest);
}

export function updateLlmConfiguration<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('update_llm_configuration', ...rest);
}

export function removeLlmConfiguration<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('remove_llm_configuration', ...rest);
}

export function testLlmConfiguration<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('test_llm_configuration', ...rest);
}

export function getLlmSignInCommand<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_llm_sign_in_command', ...rest);
}

export function signOutOfLlmConfiguration<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('sign_out_of_llm_configuration', ...rest);
}

export function getDefaultLlmPair<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_default_llm_pair', ...rest);
}

export function setDefaultLlmPair<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('set_default_llm_pair', ...rest);
}

export function listLlmPairs<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('list_llm_pairs', ...rest);
}

export function getChatPair<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_chat_pair', ...rest);
}

export function getLlmUsage<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_llm_usage', ...rest);
}

export function getUsageForResponse<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_usage_for_response', ...rest);
}

export function getConversationCost<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_conversation_cost', ...rest);
}

export function saveApiKey<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('save_api_key', ...rest);
}

export function deleteApiKey<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('delete_api_key', ...rest);
}

export function getAuthStatus<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_auth_status', ...rest);
}

export function anthropicLogout<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('anthropic_logout', ...rest);
}

export function startOauthLogin<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('start_oauth_login', ...rest);
}

export function openUrl<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('open_url', ...rest);
}

export function getPlatform<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_platform', ...rest);
}

export function getAuthCommand<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_auth_command', ...rest);
}

export function startChat<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('start_chat', ...rest);
}

export function sendMessage<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('send_message', ...rest);
}

export function savePastedImage<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('save_pasted_image', ...rest);
}

export function beginPasteUpload<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('begin_paste_upload', ...rest);
}

export function appendPasteUpload<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('append_paste_upload', ...rest);
}

export function finishPasteUpload<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('finish_paste_upload', ...rest);
}

export function discardPaste<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('discard_paste', ...rest);
}

export function submitQuestionAnswer<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('submit_question_answer', ...rest);
}

export function stopChat<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('stop_chat', ...rest);
}

export function closeChatTab<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('close_chat_tab', ...rest);
}

export function resetChatTabs<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('reset_chat_tabs', ...rest);
}

export function saveOpenCards<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('save_open_cards', ...rest);
}

export function loadOpenCards<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('load_open_cards', ...rest);
}

export function getChatSessionInfo<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_chat_session_info', ...rest);
}

export function switchChatModel<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('switch_chat_model', ...rest);
}

export function applyChatEffort<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('apply_chat_effort', ...rest);
}

export function getPlanUsage<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_plan_usage', ...rest);
}

export function getContextUsage<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_context_usage', ...rest);
}

export function tabOwningTranscript<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('tab_owning_transcript', ...rest);
}

export function retryLastTurn<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('retry_last_turn', ...rest);
}

export function queueMessage<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('queue_message', ...rest);
}

export function cancelQueuedMessage<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('cancel_queued_message', ...rest);
}

export function listAudioSources<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('list_audio_sources', ...rest);
}

export function startTranscription<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('start_transcription', ...rest);
}

export function stopTranscription<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('stop_transcription', ...rest);
}

export function pauseTranscription<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('pause_transcription', ...rest);
}

export function resumeTranscription<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('resume_transcription', ...rest);
}

export function subscribeTranscript<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('subscribe_transcript', ...rest);
}

export function listTranscripts<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('list_transcripts', ...rest);
}

export function getTranscript<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_transcript', ...rest);
}

export function deleteTranscript<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('delete_transcript', ...rest);
}

export function getTranscriptMarkdown<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_transcript_markdown', ...rest);
}

export function renameTranscript<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('rename_transcript', ...rest);
}

export function renameSpeaker<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('rename_speaker', ...rest);
}

export function transcribeTranscript<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('transcribe_transcript', ...rest);
}

export function postponeTranscription<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('postpone_transcription', ...rest);
}

export function importTranscription<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('import_transcription', ...rest);
}

export function exportTranscript<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('export_transcript', ...rest);
}

export function revealTranscriptAudio<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('reveal_transcript_audio', ...rest);
}

export function transcriptAudioClip<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('transcript_audio_clip', ...rest);
}

export function transcriptPlayableSecs<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('transcript_playable_secs', ...rest);
}

export function recommendedTranscriptionModel<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('recommended_transcription_model', ...rest);
}

export function listTranscriptionModels<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('list_transcription_models', ...rest);
}

export function downloadTranscriptionModel<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('download_transcription_model', ...rest);
}

export function deleteTranscriptionModel<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('delete_transcription_model', ...rest);
}

export function getHarnessInfo<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_harness_info', ...rest);
}

export function listConversations<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('list_conversations', ...rest);
}

export function getConversation<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_conversation', ...rest);
}

export function deleteConversation<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('delete_conversation', ...rest);
}

export function getProjectMemory<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_project_memory', ...rest);
}

export function resumeConversation<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('resume_conversation', ...rest);
}

export function listProjects<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('list_projects', ...rest);
}

export function setDefaultProject<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('set_default_project', ...rest);
}

export function reorderProjects<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('reorder_projects', ...rest);
}

export function addProject<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('add_project', ...rest);
}

export function removeProject<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('remove_project', ...rest);
}

export function getSystemHealth<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_system_health', ...rest);
}

export function restartService<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('restart_service', ...rest);
}

export function stopService<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('stop_service', ...rest);
}

export function startProject<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('start_project', ...rest);
}

export function stopProject<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('stop_project', ...rest);
}

export function restartProject<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('restart_project', ...rest);
}

export function getAllLogs<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_all_logs', ...rest);
}

export function listAvailableIdes<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('list_available_ides', ...rest);
}

export function selectIde<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('select_ide', ...rest);
}

export function disconnectIde<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('disconnect_ide', ...rest);
}

export function getSelectedIde<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_selected_ide', ...rest);
}

export function pluginBridgeGetCredentials<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('plugin_bridge_get_credentials', ...rest);
}

export function pluginBridgeGetStatus<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('plugin_bridge_get_status', ...rest);
}

export function checkForUpdate<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('check_for_update', ...rest);
}

export function installUpdateAndReconcile<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('install_update_and_reconcile', ...rest);
}

export function getUpdateSettings<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_update_settings', ...rest);
}

export function setUpdateSettings<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('set_update_settings', ...rest);
}

export function getBundleReconcileState<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_bundle_reconcile_state', ...rest);
}

export function getFeatureFlags<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_feature_flags', ...rest);
}

export function setFeatureFlag<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('set_feature_flag', ...rest);
}

export function getTranscriptPrompts<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_transcript_prompts', ...rest);
}

export function setTranscriptPrompts<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('set_transcript_prompts', ...rest);
}

export function exportDiagnostics<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('export_diagnostics', ...rest);
}

export function getIntegrations<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_integrations', ...rest);
}

export function setIntegrationEnabled<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('set_integration_enabled', ...rest);
}

export function browserStatus<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('browser_status', ...rest);
}

export function browserPairingStart<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('browser_pairing_start', ...rest);
}

export function browserPairingConfirm<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('browser_pairing_confirm', ...rest);
}

export function browserPairingRevoke<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('browser_pairing_revoke', ...rest);
}

export function browserSessionOpen<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('browser_session_open', ...rest);
}

export function browserSessionEnd<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('browser_session_end', ...rest);
}

export function browserSessionStop<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('browser_session_stop', ...rest);
}

export function browserSettings<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('browser_settings', ...rest);
}

export function setBrowserSettings<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('set_browser_settings', ...rest);
}

export function getGitRepositories<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_git_repositories', ...rest);
}

export function addGitRepository<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('add_git_repository', ...rest);
}

export function removeGitRepository<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('remove_git_repository', ...rest);
}

export function testGitlabConnection<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('test_gitlab_connection', ...rest);
}

export function setOsIntegrationEnabled<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('set_os_integration_enabled', ...rest);
}

export function validateOsIntegrationsOnStartup<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('validate_os_integrations_on_startup', ...rest);
}

export function saveIntegrationCredentials<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('save_integration_credentials', ...rest);
}

export function saveRedmineMappings<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('save_redmine_mappings', ...rest);
}

export function deleteIntegrationCredentials<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('delete_integration_credentials', ...rest);
}

export function getPendingChanges<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_pending_changes', ...rest);
}

export function applyPendingChanges<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('apply_pending_changes', ...rest);
}

export function startSharepointOauth<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('start_sharepoint_oauth', ...rest);
}

export function cancelSharepointOauth<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('cancel_sharepoint_oauth', ...rest);
}

export function startGithubOauth<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('start_github_oauth', ...rest);
}

export function cancelGithubOauth<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('cancel_github_oauth', ...rest);
}

export function startPluginOauth<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('start_plugin_oauth', ...rest);
}

export function cancelPluginOauth<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('cancel_plugin_oauth', ...rest);
}

export function startSlackOauth<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('start_slack_oauth', ...rest);
}

export function cancelSlackOauth<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('cancel_slack_oauth', ...rest);
}

export function getSlackFeatures<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_slack_features', ...rest);
}

export function getSlackMessageFooter<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_slack_message_footer', ...rest);
}

export function setSlackMessageFooter<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('set_slack_message_footer', ...rest);
}

export function validateRedmineCredentials<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('validate_redmine_credentials', ...rest);
}

export function fetchRedmineEnumerations<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('fetch_redmine_enumerations', ...rest);
}

export function getPlugins<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_plugins', ...rest);
}

export function peekPluginManifest<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('peek_plugin_manifest', ...rest);
}

export function installPlugin<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('install_plugin', ...rest);
}

export function removePlugin<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('remove_plugin', ...rest);
}

export function setPluginEnabled<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('set_plugin_enabled', ...rest);
}

export function savePluginCredentials<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('save_plugin_credentials', ...rest);
}

export function deletePluginCredentials<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('delete_plugin_credentials', ...rest);
}

export function deletePluginCredentialField<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('delete_plugin_credential_field', ...rest);
}

export function pluginSaveSettings<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('plugin_save_settings', ...rest);
}

export function pluginLoadSettings<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('plugin_load_settings', ...rest);
}

export function listSlashCommands<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('list_slash_commands', ...rest);
}

export function invalidateSlashCache<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('invalidate_slash_cache', ...rest);
}

export function getGitBranch<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_git_branch', ...rest);
}

export function openFilesFoldersPane<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('open_files_folders_pane', ...rest);
}

export function detectCloudstoragePath<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('detect_cloudstorage_path', ...rest);
}

export function requestMicrophonePermission<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('request_microphone_permission', ...rest);
}

export function microphonePermissionStatus<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('microphone_permission_status', ...rest);
}

export function openMicrophonePane<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('open_microphone_pane', ...rest);
}

export function openAudioCapturePane<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('open_audio_capture_pane', ...rest);
}

export function getNotificationSettings<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('get_notification_settings', ...rest);
}

export function setNotificationPrefs<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('set_notification_prefs', ...rest);
}

export function getKeepAwake<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('get_keep_awake', ...rest);
}

export function setKeepAwake<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('set_keep_awake', ...rest);
}

export function requestNotificationPermission<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('request_notification_permission', ...rest);
}

export function openNotificationSettings<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('open_notification_settings', ...rest);
}

/** @internal */
export function e2eChatSpawn<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('e2e_chat_spawn', ...rest);
}

/** @internal */
export function e2eLastAppliedEffort<T = unknown>(
  tauri: TauriInvoker,
  ...rest: CommandRest
): Promise<T> {
  return tauri.invoke<T>('e2e_last_applied_effort', ...rest);
}

/** @internal */
export function e2eRestartApp<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {
  return tauri.invoke<T>('e2e_restart_app', ...rest);
}
