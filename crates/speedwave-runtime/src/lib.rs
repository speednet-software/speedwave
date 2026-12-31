//! Speedwave runtime — SSOT for all Lima/WSL2/nerdctl container orchestration, compose rendering,
//! resource budgeting, and host-side process management. The CLI and Desktop depend on this crate.

mod access_policy;
mod audit;
mod binary;
mod build;
mod bundle;
mod chat_history;
mod claude_home;
mod claude_managed;
mod claude_settings;
mod cloudstorage;
mod compose;
mod config;
mod consts;
mod defaults;
mod diagnostic_sources;
mod engine_path;
mod export_window;
mod feature_flags;
mod firewall;
mod fs_security;
mod git_allowlist;
mod gitlab_connection_test;
mod harness;
mod harness_session;
mod host_listener;
mod host_mcp_process;
mod host_memory;
mod http_client;
mod llm_configurations;
mod llm_egress;
mod llm_policy;
mod llm_selection;
mod log_file;
mod log_sanitizer;
mod log_ts;
mod managed_config;
mod mcp_os_process;
mod message_footer;
mod mirror_relay;
mod model_id;
mod oauth_login;
mod oauth_persist;
mod oauth_refresh;
mod openai_models;
mod os_prereqs;
mod pastes;
mod pii_key;
mod pii_ner_service;
mod pii_policy;
mod pinned_dir;
mod pkce;
mod plugin;
mod plugin_bridge;
mod project;
mod prompts;
mod provision;
mod resources;
mod runtime;
mod secret_store;
mod secrets_tmpfs;
mod session;
mod settings;
mod signing;
mod slash;
mod stacks;
mod stream;
mod telemetry_env;
mod transcript_prompts;
#[cfg(feature = "audio-transcription")]
mod transcription;
mod tz;
mod update;
mod update_channel;
mod url_validation;
mod usage;
mod usage_cost;
mod validation;

/// The items other crates use, grouped by the module they come from.
pub mod api {
    /// Items of `access_policy` that other crates use.
    pub mod access_policy {
        pub use crate::access_policy::{
            integration_access_state, read_only_state, set_integration_access, set_read_only,
        };
    }
    /// Items of `binary` that other crates use.
    pub mod binary {
        pub use crate::binary::{
            command, interactive_command, run_powershell, run_with_timeout,
            run_with_timeout_capture, run_wsl_bounded, system_command, system_powershell_path,
        };
    }
    /// Items of `build` that other crates use.
    pub mod build {
        pub use crate::build::{
            build_enabled_images, build_missing_images_locked, char_boundary_at_or_after,
            char_boundary_at_or_before, enabled_images, images_exist,
            prune_orphan_current_bundle_images_locked, prune_superseded_images, resolve_build_root,
            resolve_mcp_os_script, resolve_pii_ner_artifact_dir, user_facing_engine_error,
            user_facing_silent_engine_error, with_build_lock, with_build_lock_in,
            write_resources_marker, EngineDidNotAnswer, ImageCheckCancelled,
            SnapshotterRecoveryFailed,
        };
    }
    /// Items of `bundle` that other crates use.
    pub mod bundle {
        #[cfg(target_os = "windows")]
        pub use crate::bundle::resolve_bundled_windows_script;
        pub use crate::bundle::{
            browser_host_asset, generate_bundle_manifest, hash_inputs_resolvable,
            load_bundle_state, load_current_bundle_manifest, manifest_app_version_in,
            prune_unshipped_files, required_bundled_assets, save_bundle_state,
            sync_claude_resources, validate_bundled_runtime_assets, BundleManifest,
            BundleReconcilePhase, BundleState, BundledAssetKind, BUNDLE_MANIFEST_FILE,
        };
    }
    /// Items of `chat_history` that other crates use.
    pub mod chat_history {
        pub use crate::chat_history::{
            ChatHistory, Conversation, ConversationSummary, ExportError, HistoryError,
            HistoryExport, ImportReport, LegacySession, Recorder, ResumeFrom, SessionStart,
        };
    }
    /// Items of `claude_home` that other crates use.
    pub mod claude_home {
        pub use crate::claude_home::{
            claude_config_dir, claude_home_dir, has_anthropic_oauth_credentials,
            remove_claude_credentials,
        };
    }
    /// Items of `claude_settings` that other crates use.
    pub mod claude_settings {
        pub use crate::claude_settings::{
            clear_model_pin, get_model_picker, get_model_pin, normalize_model_pin,
            restore_model_pin, set_model_pin, take_legacy_effort_pin,
        };
    }
    /// Items of `cloudstorage` that other crates use.
    pub mod cloudstorage {
        pub use crate::cloudstorage::{
            check_project_readable_or_err, detect_cloudstorage_provider, CloudStorageProvider,
            CLOUDSTORAGE_TCC_PREFIX, TCC_USER_REMEDIATION_MESSAGE,
        };
    }
    /// Items of `compose` that other crates use.
    pub mod compose {
        pub use crate::compose::{
            anthropic_login_unset_keys, browser_endpoint_bearer, browser_url_state,
            canonicalize_local_base_url, compose_output_path_in, container_facing_port,
            container_facing_port_for, default_base_url, ensure_provider_selected, host_addressing,
            host_bind_address, host_bind_port_for_container_facing, host_bridges_from_disk,
            invalidate_host_addressing_cache, mirror_relay_port, ner_url_state,
            prepare_ide_lock_dir, read_local_llm_token_opt_in, recorded_pii_ner_service_in,
            remove_llm_provider_key_in, render_compose, rendered_service_env_in, save_compose_in,
            strip_trailing_v1, validate_base_url, worker_os_url_state, write_llm_provider_key_in,
            HostAddressing, HostAddressingComputer, HostBridgeRegistration, HostBridgesInfo,
            RenderedUrlState, SecurityCheck, SecurityExpectedPaths, SecurityRule,
            SecurityViolation, DEFAULT_NER_LABELS, HOST_ONLY_BIND_IPV4_FALLBACK,
            HOST_ONLY_BIND_IPV6, PROXY_BASE_URL,
        };
        #[cfg(any(test, feature = "test-support"))]
        pub use crate::compose::{
            pin_addressing_computer, pin_direct_addressing, pin_mirrored_addressing,
        };
    }
    /// Items of `config` that other crates use.
    pub mod config {
        pub use crate::config::{
            is_foreign_anthropic_model, is_local_provider, migrate_llm, resolve_claude_config,
            resolve_integrations, resolve_project_config, resolve_telemetry,
            sync_llm_legacy_fields, AnthropicEvidence, ClaudeOverrides, IntegrationConfig,
            IntegrationsConfig, LlmActive, LlmConfig, LlmProviderEntry, LlmProviderKind,
            ManagedTelemetryConfig, NotificationPrefs, OsIntegrationsConfig, OtlpProtocol,
            PiiPolicyDefinition, PiiPolicyUserConfig, ResolvedClaudeConfig,
            ResolvedIntegrationsConfig, ResolvedTelemetry, SelectedIde, TelemetryConfig,
            ANTHROPIC_PROVIDER_ID, LLM_SCHEMA_VERSION, LOCAL_PROVIDERS,
        };
    }
    /// Items of `consts` that other crates use.
    pub mod consts {
        #[cfg(target_os = "windows")]
        pub use crate::consts::wsl_automount_options;
        pub use crate::consts::{
            claude_session_log_path, cli_binary_filename, cli_install_path, cli_install_path_for,
            cli_log_path_under, compose_prefix, compose_service_name, container_uid_gid, data_dir,
            data_dir_from_cli_exe, derive_cli_binary_name_from, find_mcp_service,
            find_slack_feature, installed_cli_filename, lima_vm_name,
            strip_compose_container_prefix, wsl_distro_name, FieldStorage, SlackFeature,
            BROWSER_MCP_LOCK_FILE, BUNDLE_RESOURCES_ENV, CLAUDE_DISABLE_NONESSENTIAL_TRAFFIC_ENV,
            CLAUDE_HOME_SUBDIR, CLAUDE_OFFLINE_HTTPS_PROXY, CLI_BINARY, CLI_BIN_SUBDIR,
            CLOUDSTORAGE_TCC_PREFIX, COMPOSE_PREFIX, CONTAINER_EXEC_PROBE_TIMEOUT, DATA_DIR,
            DATA_DIR_ENV, EXIT_CLEANUP_TIMEOUT_SECS, GITHUB_OAUTH_CLIENT_ID, GITHUB_OAUTH_SCOPES,
            HOST_GATEWAY_ALIAS, HTTP_MAX_RESPONSE_BODY_BYTES, HTTP_REQUEST_TIMEOUT,
            LIMA_VZ_HOST_IP, MAX_CREDENTIAL_BYTES, MCP_OS_LOCK_FILE, MCP_OS_LOG_FILE,
            MIRROR_RELAY_GATEWAY_IP, NODEJS_SUBDIR, OAUTH_SUBDIR, OPENROUTER_DEFAULT_MODEL,
            PII_MAX_RULES, PII_NER_AUTH_HEADER, PII_NER_AUTH_TOKEN_FILE, PII_NER_LOCK_FILE,
            PLUGIN_INSTRUCTIONS_MAX_BYTES, PLUGIN_SETTINGS_MAX_BYTES, RESOURCES_MARKER,
            SHAREPOINT_OAUTH_SCOPES, SLACK_FEATURES, SLACK_FEATURES_FILE,
            SLACK_MESSAGE_FOOTER_FILE, SLACK_OAUTH_AUTHORIZE_URL, SLACK_OAUTH_BASE_SCOPES,
            SLACK_OAUTH_CLIENT_ID, SLACK_OAUTH_REDIRECT_PORT, SLACK_OAUTH_TOKEN_URL,
            SPEEDWAVE_EXEC_WRAPPER, SYSTEM_CHECK_FAILED_PREFIX, TOGGLEABLE_MCP_SERVICES,
            TOGGLEABLE_OS_SERVICES, UPDATE_CHECK_INTERVAL_HOURS,
        };
    }
    /// Items of `defaults` that other crates use.
    pub mod defaults {
        pub use crate::defaults::{
            anthropic_wire_model_id, canonical_anthropic_model_id, resolve_model_alias,
            AnthropicModelInfo, AnthropicPlan, ModelPricing, OneMillionContext, ANTHROPIC_MODELS,
            CLAUDE_CODE_MODEL_ALIASES, DEFAULT_FLAGS, DEFAULT_MODEL_ALIAS, EFFORT_LEVELS,
            MCP_CONFIG_PATH, ONE_MILLION_SUFFIX,
        };
    }
    /// Items of `diagnostic_sources` that other crates use.
    pub mod diagnostic_sources {
        pub use crate::diagnostic_sources::{
            resolve_file_path, DiagnosticSource, DIAGNOSTIC_SOURCES, SERIAL_LOG_EXPORT_BYTES,
        };
    }
    /// Items of `engine_path` that other crates use.
    pub mod engine_path {
        pub use crate::engine_path::strip_extended_length_prefix;
    }
    /// Items of `export_window` that other crates use.
    pub mod export_window {
        pub use crate::export_window::{apply, rotated_file_ends_before, ExportWindow};
    }
    /// Items of `feature_flags` that other crates use.
    pub mod feature_flags {
        pub use crate::feature_flags::Feature;
    }
    /// Items of `firewall` that other crates use.
    pub mod firewall {
        pub use crate::firewall::ensure_firewall_rule;
    }
    /// Items of `fs_security` that other crates use.
    pub mod fs_security {
        pub use crate::fs_security::{ensure_data_dir_permissions, is_bridge_lock_root};
    }
    /// Items of `git_allowlist` that other crates use.
    pub mod git_allowlist {
        pub use crate::git_allowlist::{
            enforced_entries, forge_host_in, normalise_entry, suggestions_in, GitEntryError,
            GitForgeService,
        };
    }
    /// Items of `gitlab_connection_test` that other crates use.
    pub mod gitlab_connection_test {
        pub use crate::gitlab_connection_test::{test_gitlab_connection, GitLabTestResult};
    }
    /// Items of `harness` that other crates use.
    pub mod harness {
        pub use crate::harness::{
            check_signed_in, claude_code, claude_code_conversation, claude_code_sessions_dir,
            claude_code_version, needs_login, probe_signed_in, summarize_transcript_head,
            HarnessCapabilities, HarnessManifest, HarnessPlugin, Interactive, TranscriptHead,
            TranscriptTail,
        };
    }
    /// Items of `host_listener` that other crates use.
    pub mod host_listener {
        pub use crate::host_listener::{
            bind_with_retry, constant_time_eq, load_or_create_persistent_token,
        };
    }
    /// Items of `host_memory` that other crates use.
    pub mod host_memory {
        pub use crate::host_memory::{read_host_memory, HostMemory};
    }
    /// Items of `host_mcp_process` that other crates use.
    pub mod host_mcp_process {
        pub use crate::host_mcp_process::{is_pid_alive, HostMcpProcess, WorkerSpec};
        /// Items of `host_mcp_process::lock` that other crates use.
        pub mod lock {
            pub use crate::host_mcp_process::lock::{read, write, LockFile, LockService};
        }
    }
    /// Items of `http_client` that other crates use.
    pub mod http_client {
        pub use crate::http_client::{build_hardened_client, error_chain, read_body_limited};
    }
    /// Items of `llm_policy` that other crates use.
    pub mod llm_policy {
        pub use crate::llm_policy::{
            ensure_llm_update_allowed, ensure_provider_allowed, keep_stored_non_anthropic,
            restrict_llm, restrict_settings,
        };
    }
    /// Items of `llm_configurations` that other crates use.
    pub mod llm_configurations {
        pub use crate::llm_configurations::{
            add_configuration, configuration, edit_configuration, list_configurations,
            offered_kinds, remove_configuration, sign_out_of_configuration, stored_key,
            ConfigurationEdit, ConfigurationError, ConfigurationList, ConfigurationStatus,
            ConfigurationView, CredentialChange, HarnessRef, KindOption, NewConfiguration,
        };
        pub use speedwave_llm_config::Kind;
    }

    /// Items of `llm_selection` that other crates use.
    pub mod llm_selection {
        pub use crate::llm_selection::{
            available_pairs, default_choice, default_pair, harness_choices, interactive_launch,
            launch_selection, set_default_pair, set_default_selection, InteractiveLaunch,
            SelectionError,
        };
        pub use speedwave_llm_config::{
            ConversationPair, DefaultPair, HarnessChoice, Pair, PinDeparture, ResolveError,
        };
    }
    /// Items of `log_file` that other crates use.
    pub mod log_file {
        pub use crate::log_file::{open_log_file, tab_tag, truncate_if_oversized, write_log_line};
    }
    /// Items of `log_sanitizer` that other crates use.
    pub mod log_sanitizer {
        pub use crate::log_sanitizer::{panic_payload_to_string, sanitize};
    }
    /// Items of `log_ts` that other crates use.
    pub mod log_ts {
        pub use crate::log_ts::{format_log_timestamp, log_timestamp};
    }
    /// Items of `message_footer` that other crates use.
    pub mod message_footer {
        pub use crate::message_footer::{
            message_footer_state, set_message_footer, write_effective_file_in,
        };
    }
    /// Items of `mcp_os_process` that other crates use.
    pub mod mcp_os_process {
        pub use crate::mcp_os_process::{is_mcp_os_alive, is_mcp_os_alive_in, McpOsProcess};
    }
    /// Items of `mirror_relay` that other crates use.
    pub mod mirror_relay {
        pub use crate::mirror_relay::{
            ensure_relay_for_port, remove_relay_for_port, remove_relay_for_port_async, RelayedPort,
        };
    }
    /// Items of `model_id` that other crates use.
    pub mod model_id {
        pub use crate::model_id::{normalize_observed, wire_model_id};
    }
    /// Items of `oauth_login` that other crates use.
    pub mod oauth_login {
        pub use crate::oauth_login::{
            disable_disconnected_service, disconnect_plugin, disconnect_service,
            feature_statuses_in, remove_credential_file_guarded, stored_app_ids, BusyPort,
            DeviceCode, GithubLogin, LoginEnd, LoginProgress, LoginRun, PluginLogin,
            PreparedPluginLogin, PreparedSharepointLogin, PreparedSlackLogin, SharepointLogin,
            SlackFeatureStatus, SlackLogin, MICROSOFT_PROVIDER_ID, SLACK_PROVIDER_ID,
        };
    }
    /// Items of `oauth_persist` that other crates use.
    pub mod oauth_persist {
        pub use crate::oauth_persist::{
            ensure_provider_data_object, oauth_json_key_for, write_oauth_state, OAuthStateParams,
            IDENTITY_KEYS,
        };
    }
    /// Items of `oauth_refresh` that other crates use.
    pub mod oauth_refresh {
        pub use crate::oauth_refresh::{
            refresh_now_with_timeout, service_display_name, spawn_session_refresher,
            RefreshOutcome, ServiceRefresh, SessionRefresher,
        };
    }
    /// Items of `os_prereqs` that other crates use.
    pub mod os_prereqs {
        pub use crate::os_prereqs::{check_os_prereqs, check_os_warnings, PrereqViolation};
    }
    /// Items of `pastes` that other crates use.
    pub mod pastes {
        pub use crate::pastes::{
            container_paste_path, open_pastes_dir, PASTES_DIR, UPLOAD_PART_SUFFIX,
        };
    }
    /// Items of `pii_key` that other crates use.
    pub mod pii_key {
        pub use crate::pii_key::{ensure_project_key_in, read_project_key_in};
    }
    /// Items of `pii_ner_service` that other crates use.
    pub mod pii_ner_service {
        pub use crate::pii_ner_service::{
            demand_for_attach, demand_for_start, project_wants_ner, Demand, DetectorHolder,
            DetectorHost, DetectorRun, DetectorStatus, Guardian,
        };
    }
    /// Items of `pii_policy` that other crates use.
    pub mod pii_policy {
        pub use crate::pii_policy::{
            builtin_templates, pii_ner_enabled_for_project, pii_ner_enabled_for_project_in,
            pii_protection_active, policy_config_path_in, policy_to_store,
            rejected_forced_policies, resolve_pii_ner, resolve_pii_policy, rule_library,
            validate_user_policy_config, KeywordV3, OwnRuleV3, ResolvedPiiPolicy, RuleFlags,
            RuleOutput,
        };
    }
    /// Items of `pinned_dir` that other crates use.
    pub mod pinned_dir {
        pub use crate::pinned_dir::PinnedDir;
    }
    /// Items of `pkce` that other crates use.
    pub mod pkce {
        pub use crate::pkce::{generate_pkce, generate_state};
    }
    /// Items of `plugin` that other crates use.
    pub mod plugin {
        pub use crate::plugin::{
            audit_all, audit_failure_fix, blocks_plugin_readiness, ensure_plugin_images,
            entry_for_key, install_plugin, is_installed_in, is_valid_slug, list_for_ui,
            list_installed_from_dir, list_installed_plugins, list_verified_plugins,
            missing_required_credentials_in, oauth_seed_file_in, oauth_seed_keys_in,
            oauth_state_file, oauth_state_file_in, peek_plugin_manifest,
            plugin_credential_present_in, read_oauth_seed_in, remove_plugin,
            remove_plugin_oauth_data_in, remove_plugin_secret_in, remove_plugin_secrets_in,
            require_verified_manifest, resolve_oauth_endpoints, save_plugin_credentials_in,
            set_plugin_enabled, slug_for_key, token_dir_in, validate_credential_field,
            validate_credential_value, write_settings_file, AuthFieldDef, AuthFieldValidation,
            HostBridgeCollisionPolicy, HostBridgeManifest, HostBridgeOriginPolicy,
            HostBridgeRoleAuth, InstallOutcome, OAuthAuthStyle, OAuthGrantType, OAuthRedirectHost,
            PluginListEntry, PluginManifest, PluginManifestSummary, PluginOAuthSpec, TokenMount,
            VerificationStatus,
        };
        pub use crate::plugin_bridge::{
            bridge_storage, lock_body, remove_bridge_state, remove_project_bridge_state,
            BridgeStorage,
        };
    }
    /// Items of `project` that other crates use.
    pub mod project {
        pub use crate::project::{
            add_project, check_registered, registered_project_names, remove_project,
            reorder_projects, set_default_project,
        };
    }
    /// Items of `provision` that other crates use.
    pub mod provision {
        pub use crate::provision::ensure_windows_invariants;
        #[cfg(any(target_os = "windows", test))]
        pub use crate::provision::TerminateOnChange;
        #[cfg(target_os = "macos")]
        pub use crate::provision::{ensure_lima_vm_config, init_vm_macos};
        #[cfg(target_os = "windows")]
        pub use crate::provision::{
            ensure_wsl_distro_metadata, ensure_wslconfig_vpn_compat, init_vm_windows,
        };
    }
    /// Items of `harness_session` that other crates use.
    pub mod harness_session {
        pub use crate::harness_session::{
            invalidate_commands, list_commands_without_session, open, validate_message_id,
            validate_session_id, AccountInfo, ControlError, ControlQuery, HarnessSession,
            HistoryBlock, HistoryMessage, HistoryRole, InstanceSlot, ModelRow, ModelSwitchOutcome,
            NormalizedToolInput, OpenError, OperationError, OperationFailure, PendingTitle, Resume,
            ResumeSnapshot, SessionEnd, SessionError, SessionEvent, SessionEvents, SessionInfo,
            SessionLog, SessionRequest, SlashCommand, SlashKind, StreamEvent, SubagentCall,
            TaskState, ToolInput, ToolKind, TurnOrigin, TurnUsage, WireContentBlock, WorkflowAgent,
            WorkflowPhase, MAX_MODEL_LEN, MODEL_SETTLE_WAIT,
        };
    }
    /// Items of `resources` that other crates use.
    pub mod resources {
        pub use crate::resources::{
            is_oom_exit, is_oom_exit_code, MAX_CHAT_TABS, OOM_EXIT_CODE, OOM_MESSAGE,
        };
    }
    /// Items of `runtime` that other crates use.
    pub mod runtime {
        pub use crate::runtime::wsl::is_wsl_unc;
        pub use crate::runtime::{
            begin_engine_teardown, compose_validate_with_retry, decode_wsl_output, detect_runtime,
            engine_teardown_started, ensure_exec_healthy, ensure_exec_healthy_guarded,
            project_claude_container_name, project_has_compose_file, project_stack_runs,
            LockedRuntime,
        };
        #[cfg(any(test, feature = "test-support"))]
        pub use crate::runtime::{
            lock_acquisitions_for_test, undo_engine_teardown, with_project_compose_lock_in_for_test,
        };
        /// Items of `runtime::mock_runtime` that other crates use.
        #[cfg(any(test, feature = "test-support"))]
        pub mod mock_runtime {
            pub use crate::runtime::mock_runtime::{MockHandles, MockRuntimeBuilder};
        }
    }
    /// Items of `secret_store` that other crates use.
    pub mod secret_store {
        pub use crate::secret_store::{builtin_secret_fields, is_builtin_secret_field};
    }
    /// Items of `session` that other crates use.
    pub mod session {
        pub use crate::session::{
            any_cli_session_active, instance_env_argv, is_session_id, kill_by_instance_command,
            new_instance_id, read_current_session_id, read_open_cards, reap_instance,
            reap_unconfirmed, remove_current_session_id, remove_stale_session_id_files,
            write_open_cards, CliSessionGuard, OpenCard, OpenCards, QueuedMessageService,
            SESSION_INSTANCE_ENV,
        };
    }
    /// Items of `settings` that other crates use.
    pub mod settings {
        #[cfg(any(test, feature = "test-support"))]
        pub use crate::settings::register_project_in;
        pub use crate::settings::{
            apply, apply_managed_change, apply_with, import_legacy_config, limits, load, load_in,
            load_machine, load_telemetry, load_user, machine_file_exists, machine_settings_schema,
            managed_config_schema, migrate_machine_file, migrate_project_file, plan, plan_with,
            project_settings_schema, update, update_in, update_machine, Applied, ApplyError,
            ApplyInput, Change, Effective, Intent, Limits, Locks, MachineSettings, ManagedApplied,
            Plan, PlanId, ProjectSettings, RegisteredProject, RestartNeeded, Saved, ServicePlan,
            SettingsError, Stop, TelemetryLayers, LEGACY_CONFIG_FILE,
        };
    }
    /// Items of `slash` that other crates use.
    pub mod slash {
        pub use crate::slash::is_bare_slash;
        pub use speedwave_harness_protocol::parse_control_command;
    }
    /// Stack reads and operations.
    pub mod stacks {
        pub use crate::stacks::{
            running_projects, RestartNeeded, ServiceReport, StackError, StackProject,
            StackSnapshot, Stacks, VmMemory,
        };
    }
    /// Items of `stream` that other crates use.
    pub mod stream {
        pub use crate::stream::{
            AskUserOption, AskUserQuestionItem, QueuedMessage, TurnErrorKind,
            MAX_ASK_USER_QUESTIONS, MAX_ASK_USER_WIRE_BYTES,
        };
        /// Items of `stream::state_tree` that other crates use.
        pub mod state_tree {
            pub use crate::stream::state_tree::MessageBlock;
        }
    }
    /// Items of `telemetry_env` that other crates use.
    pub mod telemetry_env {
        pub use crate::telemetry_env::TelemetryField;
    }
    /// Items of `transcription` that other crates use.
    #[cfg(feature = "audio-transcription")]
    pub mod transcription {
        pub use crate::transcription::{
            accel_label, catalog_model, decode_threads, detect_audio_capture,
            finalize_model_for_this_build, gpu_class, live_model_for_this_build, run_finalize,
            supported_formats, wav_duration, whisper_model, AudioCapture, AudioSource,
            AudioSourceInfo, CaptureCapabilities, CatalogModel, DecodeCancel, DiarizeError,
            Diarizer, DiarizerLoader, DownloadProgress, DriverConfig, DriverError,
            FileAudioCapture, FinalizeConfig, GpuClass, Language, ModelStatusEntry, ModelStore,
            ModelStoreError, NemotronDiarizer, Segment, SpeakerTurn, StopSignal, StoreError,
            TranscribeOptions, Transcriber, TranscriptDriver, TranscriptEvent, TranscriptSession,
            TranscriptStatus, TranscriptStore, TranscriptSummary, WhisperCppTranscriber,
            WhisperModelInfo, DIARIZATION_MODEL, IMPORTED_FILE_NOT_CAPTURED, IMPORT_EXTENSIONS,
            SAMPLE_RATE_HZ,
        };
        /// Items of `transcription::accel` that other crates use.
        pub mod accel {
            pub use crate::transcription::accel::{gpu_class, GpuClass};
        }
        /// Items of `transcription::audio` that other crates use.
        pub mod audio {
            pub use crate::transcription::audio::parse_wav_to_channels_f32;
        }
        /// Items of `transcription::recording` that other crates use.
        pub mod recording {
            pub use crate::transcription::recording::{clip, playable_until};
        }
        /// Items of `transcription::transcriber` that other crates use.
        pub mod transcriber {
            pub use crate::transcription::transcriber::TranscriptSource;
        }
    }
    /// Items of `transcript_prompts` that other crates use.
    pub mod transcript_prompts {
        pub use crate::transcript_prompts::{TranscriptPrompt, TranscriptPromptsError};
    }
    /// Items of `update` that other crates use.
    pub mod update {
        pub use crate::update::{
            is_torn_down, rollback_containers, save_snapshot, update_containers, ContainersTornDown,
        };
    }
    /// Items of `update_channel` that other crates use.
    pub mod update_channel {
        pub use crate::update_channel::{
            deserialize_channel, fetch_release_tag, read_update_channel, release_manifest_url,
            settings_path, UpdateChannel,
        };
    }
    /// Items of `url_validation` that other crates use.
    pub mod url_validation {
        pub use crate::url_validation::{
            is_private_on_premise, validate_collector_url, validate_url, PrivatePolicy,
        };
    }
    /// Items of `usage` that other crates use.
    pub mod usage {
        pub use crate::usage::{
            conversation_cost_in, get_usage_for_response_in, read_usage_summary_in,
            rotate_usage_if_large_in, scan_usage_window_in, session_cost_for_window_in,
            usage_file_in, ResponseUsage, UsageSummary,
        };
    }
    /// Items of `usage_cost` that other crates use.
    pub mod usage_cost {
        pub use crate::usage_cost::{
            enrich_cost_with_in, pending_deferred_gen_ids, read_cost_cache_in,
        };
    }
    /// Items of `validation` that other crates use.
    pub mod validation {
        pub use crate::validation::validate_project_name;
    }
}

/// Test-only re-export of the host build-output dir names.
#[cfg(any(test, feature = "test-support"))]
pub mod bundle_test_support {
    /// Host build-output dir names that tests walking the repo must skip.
    pub const HOST_BUILD_OUTPUT_DIRS: &[&str] = crate::bundle::HOST_BUILD_OUTPUT_DIRS;
}

/// Test-only re-exports of internal transaction helpers.
#[cfg(any(test, feature = "test-support"))]
pub mod update_test_support {
    pub use crate::update::maybe_prune_previous_bundle;
}
