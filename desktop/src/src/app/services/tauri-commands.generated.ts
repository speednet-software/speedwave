type CommandArgs = Record<string, unknown> | number[] | ArrayBuffer | Uint8Array;

interface CommandOptions {
  headers: Headers | Record<string, string>;
}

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
  | 'defer_container_start'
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
  | 'restart_llm_proxy'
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
  | 'get_llm_usage'
  | 'get_usage_for_response'
  | 'get_session_cost'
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
  | 'list_conversations'
  | 'get_conversation'
  | 'delete_conversation'
  | 'get_project_memory'
  | 'resume_conversation'
  | 'list_projects'
  | 'switch_project'
  | 'add_project'
  | 'remove_project'
  | 'get_health'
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
  | 'export_diagnostics'
  | 'get_integrations'
  | 'set_integration_enabled'
  | 'get_git_repositories'
  | 'add_git_repository'
  | 'remove_git_repository'
  | 'set_os_integration_enabled'
  | 'validate_os_integrations_on_startup'
  | 'save_integration_credentials'
  | 'save_redmine_mappings'
  | 'delete_integration_credentials'
  | 'restart_integration_containers'
  | 'recreate_project_containers'
  | 'start_sharepoint_oauth'
  | 'cancel_sharepoint_oauth'
  | 'start_github_oauth'
  | 'cancel_github_oauth'
  | 'start_plugin_oauth'
  | 'cancel_plugin_oauth'
  | 'start_slack_oauth'
  | 'cancel_slack_oauth'
  | 'get_slack_features'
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

export function checkRuntime<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('check_runtime', args, options);
}

export function initVm<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('init_vm', args, options);
}

export function createProject<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('create_project', args, options);
}

export function linkCli<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('link_cli', args, options);
}

export function runSystemCheck<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('run_system_check', args, options);
}

export function isSetupComplete<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('is_setup_complete', args, options);
}

export function buildImages<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('build_images', args, options);
}

export function startContainers<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('start_containers', args, options);
}

export function retryBundleReconcile<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('retry_bundle_reconcile', args, options);
}

export function deferContainerStart<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('defer_container_start', args, options);
}

export function checkContainersRunning<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('check_containers_running', args, options);
}

export function factoryReset<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('factory_reset', args, options);
}

export function getLlmConfig<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_llm_config', args, options);
}

export function getActiveProviderSummary<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_active_provider_summary', args, options);
}

export function getDefaultBaseUrl<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_default_base_url', args, options);
}

export function getOpenrouterDefaultModel<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_openrouter_default_model', args, options);
}

export function listAnthropicModels<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('list_anthropic_models', args, options);
}

export function updateLlmConfig<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('update_llm_config', args, options);
}

export function setLlmProviderKey<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('set_llm_provider_key', args, options);
}

export function setProviderModel<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('set_provider_model', args, options);
}

export function clearActiveLlmProvider<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('clear_active_llm_provider', args, options);
}

export function restartLlmProxy<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('restart_llm_proxy', args, options);
}

export function getSecretStoreStatus<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_secret_store_status', args, options);
}

export function resetSecretStore<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('reset_secret_store', args, options);
}

export function getAccessSettings<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_access_settings', args, options);
}

export function setReadOnlyMode<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('set_read_only_mode', args, options);
}

export function getIntegrationAccess<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_integration_access', args, options);
}

export function setIntegrationAccessMode<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('set_integration_access_mode', args, options);
}

export function getEffortPin<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_effort_pin', args, options);
}

export function setEffortPin<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('set_effort_pin', args, options);
}

export function getModelHint<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_model_hint', args, options);
}

export function getModelPin<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_model_pin', args, options);
}

export function setModelPin<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('set_model_pin', args, options);
}

export function clearModelPin<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('clear_model_pin', args, options);
}

export function restoreModelPin<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('restore_model_pin', args, options);
}

export function listModelPicker<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('list_model_picker', args, options);
}

export function getTelemetryConfig<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_telemetry_config', args, options);
}

export function updateTelemetryConfig<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('update_telemetry_config', args, options);
}

export function probeOtlpEndpoint<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('probe_otlp_endpoint', args, options);
}

export function getSecurityPolicy<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_security_policy', args, options);
}

export function listSecurityPolicyTemplates<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('list_security_policy_templates', args, options);
}

export function listPiiRules<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('list_pii_rules', args, options);
}

export function updateSecurityPolicy<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('update_security_policy', args, options);
}

export function discoverLlmModels<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('discover_llm_models', args, options);
}

export function getLlmUsage<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_llm_usage', args, options);
}

export function getUsageForResponse<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_usage_for_response', args, options);
}

export function getSessionCost<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_session_cost', args, options);
}

export function getConversationCost<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_conversation_cost', args, options);
}

export function saveApiKey<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('save_api_key', args, options);
}

export function deleteApiKey<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('delete_api_key', args, options);
}

export function getAuthStatus<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_auth_status', args, options);
}

export function anthropicLogout<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('anthropic_logout', args, options);
}

export function startOauthLogin<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('start_oauth_login', args, options);
}

export function openUrl<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('open_url', args, options);
}

export function getPlatform<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_platform', args, options);
}

export function getAuthCommand<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_auth_command', args, options);
}

export function startChat<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('start_chat', args, options);
}

export function sendMessage<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('send_message', args, options);
}

export function savePastedImage<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('save_pasted_image', args, options);
}

export function beginPasteUpload<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('begin_paste_upload', args, options);
}

export function appendPasteUpload<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('append_paste_upload', args, options);
}

export function finishPasteUpload<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('finish_paste_upload', args, options);
}

export function discardPaste<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('discard_paste', args, options);
}

export function submitQuestionAnswer<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('submit_question_answer', args, options);
}

export function stopChat<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('stop_chat', args, options);
}

export function closeChatTab<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('close_chat_tab', args, options);
}

export function resetChatTabs<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('reset_chat_tabs', args, options);
}

export function getChatSessionInfo<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_chat_session_info', args, options);
}

export function switchChatModel<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('switch_chat_model', args, options);
}

export function applyChatEffort<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('apply_chat_effort', args, options);
}

export function getPlanUsage<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_plan_usage', args, options);
}

export function getContextUsage<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_context_usage', args, options);
}

export function tabOwningTranscript<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('tab_owning_transcript', args, options);
}

export function retryLastTurn<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('retry_last_turn', args, options);
}

export function queueMessage<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('queue_message', args, options);
}

export function cancelQueuedMessage<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('cancel_queued_message', args, options);
}

export function listAudioSources<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('list_audio_sources', args, options);
}

export function startTranscription<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('start_transcription', args, options);
}

export function stopTranscription<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('stop_transcription', args, options);
}

export function pauseTranscription<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('pause_transcription', args, options);
}

export function resumeTranscription<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('resume_transcription', args, options);
}

export function subscribeTranscript<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('subscribe_transcript', args, options);
}

export function listTranscripts<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('list_transcripts', args, options);
}

export function getTranscript<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_transcript', args, options);
}

export function deleteTranscript<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('delete_transcript', args, options);
}

export function getTranscriptMarkdown<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_transcript_markdown', args, options);
}

export function renameTranscript<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('rename_transcript', args, options);
}

export function renameSpeaker<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('rename_speaker', args, options);
}

export function transcribeTranscript<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('transcribe_transcript', args, options);
}

export function postponeTranscription<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('postpone_transcription', args, options);
}

export function importTranscription<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('import_transcription', args, options);
}

export function exportTranscript<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('export_transcript', args, options);
}

export function revealTranscriptAudio<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('reveal_transcript_audio', args, options);
}

export function transcriptAudioClip<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('transcript_audio_clip', args, options);
}

export function transcriptPlayableSecs<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('transcript_playable_secs', args, options);
}

export function recommendedTranscriptionModel<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('recommended_transcription_model', args, options);
}

export function listTranscriptionModels<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('list_transcription_models', args, options);
}

export function downloadTranscriptionModel<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('download_transcription_model', args, options);
}

export function deleteTranscriptionModel<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('delete_transcription_model', args, options);
}

export function listConversations<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('list_conversations', args, options);
}

export function getConversation<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_conversation', args, options);
}

export function deleteConversation<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('delete_conversation', args, options);
}

export function getProjectMemory<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_project_memory', args, options);
}

export function resumeConversation<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('resume_conversation', args, options);
}

export function listProjects<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('list_projects', args, options);
}

export function switchProject<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('switch_project', args, options);
}

export function addProject<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('add_project', args, options);
}

export function removeProject<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('remove_project', args, options);
}

export function getHealth<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_health', args, options);
}

export function getAllLogs<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_all_logs', args, options);
}

export function listAvailableIdes<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('list_available_ides', args, options);
}

export function selectIde<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('select_ide', args, options);
}

export function disconnectIde<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('disconnect_ide', args, options);
}

export function getSelectedIde<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_selected_ide', args, options);
}

export function pluginBridgeGetCredentials<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('plugin_bridge_get_credentials', args, options);
}

export function pluginBridgeGetStatus<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('plugin_bridge_get_status', args, options);
}

export function checkForUpdate<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('check_for_update', args, options);
}

export function installUpdateAndReconcile<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('install_update_and_reconcile', args, options);
}

export function getUpdateSettings<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_update_settings', args, options);
}

export function setUpdateSettings<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('set_update_settings', args, options);
}

export function getBundleReconcileState<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_bundle_reconcile_state', args, options);
}

export function getFeatureFlags<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_feature_flags', args, options);
}

export function setFeatureFlag<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('set_feature_flag', args, options);
}

export function exportDiagnostics<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('export_diagnostics', args, options);
}

export function getIntegrations<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_integrations', args, options);
}

export function setIntegrationEnabled<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('set_integration_enabled', args, options);
}

export function getGitRepositories<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_git_repositories', args, options);
}

export function addGitRepository<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('add_git_repository', args, options);
}

export function removeGitRepository<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('remove_git_repository', args, options);
}

export function setOsIntegrationEnabled<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('set_os_integration_enabled', args, options);
}

export function validateOsIntegrationsOnStartup<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('validate_os_integrations_on_startup', args, options);
}

export function saveIntegrationCredentials<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('save_integration_credentials', args, options);
}

export function saveRedmineMappings<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('save_redmine_mappings', args, options);
}

export function deleteIntegrationCredentials<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('delete_integration_credentials', args, options);
}

export function restartIntegrationContainers<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('restart_integration_containers', args, options);
}

export function recreateProjectContainers<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('recreate_project_containers', args, options);
}

export function startSharepointOauth<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('start_sharepoint_oauth', args, options);
}

export function cancelSharepointOauth<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('cancel_sharepoint_oauth', args, options);
}

export function startGithubOauth<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('start_github_oauth', args, options);
}

export function cancelGithubOauth<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('cancel_github_oauth', args, options);
}

export function startPluginOauth<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('start_plugin_oauth', args, options);
}

export function cancelPluginOauth<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('cancel_plugin_oauth', args, options);
}

export function startSlackOauth<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('start_slack_oauth', args, options);
}

export function cancelSlackOauth<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('cancel_slack_oauth', args, options);
}

export function getSlackFeatures<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_slack_features', args, options);
}

export function validateRedmineCredentials<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('validate_redmine_credentials', args, options);
}

export function fetchRedmineEnumerations<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('fetch_redmine_enumerations', args, options);
}

export function getPlugins<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_plugins', args, options);
}

export function peekPluginManifest<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('peek_plugin_manifest', args, options);
}

export function installPlugin<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('install_plugin', args, options);
}

export function removePlugin<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('remove_plugin', args, options);
}

export function setPluginEnabled<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('set_plugin_enabled', args, options);
}

export function savePluginCredentials<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('save_plugin_credentials', args, options);
}

export function deletePluginCredentials<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('delete_plugin_credentials', args, options);
}

export function deletePluginCredentialField<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('delete_plugin_credential_field', args, options);
}

export function pluginSaveSettings<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('plugin_save_settings', args, options);
}

export function pluginLoadSettings<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('plugin_load_settings', args, options);
}

export function listSlashCommands<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('list_slash_commands', args, options);
}

export function invalidateSlashCache<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('invalidate_slash_cache', args, options);
}

export function getGitBranch<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_git_branch', args, options);
}

export function openFilesFoldersPane<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('open_files_folders_pane', args, options);
}

export function detectCloudstoragePath<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('detect_cloudstorage_path', args, options);
}

export function requestMicrophonePermission<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('request_microphone_permission', args, options);
}

export function microphonePermissionStatus<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('microphone_permission_status', args, options);
}

export function openMicrophonePane<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('open_microphone_pane', args, options);
}

export function openAudioCapturePane<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('open_audio_capture_pane', args, options);
}

export function getNotificationSettings<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_notification_settings', args, options);
}

export function setNotificationPrefs<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('set_notification_prefs', args, options);
}

export function getKeepAwake<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('get_keep_awake', args, options);
}

export function setKeepAwake<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('set_keep_awake', args, options);
}

export function requestNotificationPermission<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('request_notification_permission', args, options);
}

export function openNotificationSettings<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('open_notification_settings', args, options);
}

/** @internal */
export function e2eChatSpawn<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('e2e_chat_spawn', args, options);
}

/** @internal */
export function e2eLastAppliedEffort<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('e2e_last_applied_effort', args, options);
}

/** @internal */
export function e2eRestartApp<T = unknown>(
  tauri: TauriInvoker,
  args?: CommandArgs,
  options?: CommandOptions
): Promise<T> {
  return tauri.invoke<T>('e2e_restart_app', args, options);
}
