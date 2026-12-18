//! Plugin compose injection: generates MCP service definitions for enabled plugins, wires
//! `WORKER_<PLUGIN>_URL` into the hub, mounts claude-resources, injects host-bridge vars (ADR-063).

use super::secret_slots::worker_tokens_mount;
use super::{
    add_claude_env_var, add_claude_volume, add_service_env_var, ensure_host_gateway_extra_host,
    ensure_resources_dir_safe, inject_env_into, inject_worker_env, HostBridgesInfo,
};
use crate::config::ResolvedIntegrationsConfig;
use crate::consts;
use crate::engine_path::to_engine_path;
use crate::plugin;

/// Per-call inputs for `apply_plugins_from_verified`. Bundled together so each new
/// plugin-injection knob lives in one struct instead of growing the function signature.
pub(crate) struct ApplyPluginsCtx<'a> {
    pub project_name: &'a str,
    pub project_dir: &'a str,
    pub integrations: &'a ResolvedIntegrationsConfig,
    pub network_name: &'a str,
    pub bridges: &'a HostBridgesInfo,
}

/// Applies pre-verified plugins to compose YAML: generates MCP services, injects WORKER_*_URL,
/// mounts resources, sets SPEEDWAVE_PLUGINS; the caller lists+verifies once per render (ADR-051).
pub(crate) fn apply_plugins_from_verified(
    yaml: &str,
    ctx: &ApplyPluginsCtx<'_>,
    plugins: &[plugin::VerifiedPlugin],
) -> anyhow::Result<String> {
    let ApplyPluginsCtx {
        project_name,
        project_dir,
        integrations,
        network_name,
        bridges,
    } = *ctx;
    if plugins.is_empty() {
        return Ok(yaml.to_string());
    }

    let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml)?;
    let mut plugin_slugs: Vec<String> = Vec::new();

    for vp in plugins {
        let manifest = vp.manifest();
        let plugin_dir = vp.dir();
        let slug = &manifest.slug;
        let service_id = manifest.service_id.as_deref();

        plugin::validate_manifest(manifest, plugin_dir)?;

        if !integrations.is_plugin_enabled(manifest.config_key()) {
            continue;
        }

        plugin_slugs.push(format!(
            "{slug}:{}",
            &vp.tree_digest_hex()[..16.min(vp.tree_digest_hex().len())]
        ));

        if let Some(sid) = service_id {
            let compose_name = plugin::derive_compose_name(sid);
            let service_value = plugin::generate_plugin_service(
                manifest,
                vp.tree_digest_hex(),
                plugin_dir,
                project_name,
                network_name,
                &worker_tokens_mount(&compose_name)?.source(project_name),
                project_dir,
            )?;
            if let Some(services) = doc.get_mut("services").and_then(|v| v.as_mapping_mut()) {
                let key = serde_yaml_ng::Value::String(compose_name.clone());
                if services.contains_key(&key) {
                    anyhow::bail!(
                        "plugin '{slug}' would overwrite existing compose service '{compose_name}'"
                    );
                }
                services.insert(key, service_value);
            }
            if let Some(declared) = manifest.port {
                if declared != consts::PORT_WORKER {
                    log::warn!(
                        "plugin '{}' sets deprecated 'port' field ({}); ignored — \
                         all workers use port {}. See ADR-038",
                        slug,
                        declared,
                        consts::PORT_WORKER
                    );
                }
            }
            let worker_env = plugin::derive_worker_env(sid);
            let url = format!(
                "http://{}:{}",
                plugin::derive_compose_name(sid),
                consts::PORT_WORKER
            );
            inject_worker_env(&mut doc, &worker_env, &url);

            if manifest.host_bridge.is_some() {
                if let Some(registration) = bridges.bridges.iter().find(|r| r.plugin_slug == *slug)
                {
                    let compose_name = plugin::derive_compose_name(sid);
                    let container_port = super::container_facing_port(registration.port);
                    let bridge_url =
                        format!("ws://{}:{}/", consts::HOST_GATEWAY_ALIAS, container_port);
                    add_service_env_var(
                        &mut doc,
                        &compose_name,
                        &registration.url_env,
                        &bridge_url,
                    )?;
                    add_service_env_var(
                        &mut doc,
                        &compose_name,
                        &registration.token_env,
                        &registration.auth_token,
                    )?;
                    ensure_host_gateway_extra_host(&mut doc, &compose_name)?;
                }
            }
        }

        let plugin_resources = plugin::plugin_claude_resources_dir(plugin_dir);
        if plugin_resources.exists() {
            ensure_resources_dir_safe(plugin_dir, &plugin_resources)
                .map_err(|e| anyhow::anyhow!("plugin '{slug}': claude-resources unsafe: {e}"))?;
            let mount = format!(
                "{}:/speedwave/plugins/{}:ro",
                to_engine_path(&plugin_resources)?,
                slug
            );
            add_claude_volume(&mut doc, &mount)?;
        }
    }

    if !plugin_slugs.is_empty() {
        let slugs: Vec<&str> = plugin_slugs
            .iter()
            .map(|s| s.split(':').next().unwrap_or(s))
            .collect();
        add_claude_env_var(&mut doc, "SPEEDWAVE_PLUGINS", &slugs.join(","));
        let digests = plugin_slugs.join(",");
        add_claude_env_var(&mut doc, "SPW_PLUGIN_DIGESTS", &digests);
        inject_env_into(&mut doc, "mcp-hub", "SPW_PLUGIN_DIGESTS", &digests);
    }

    Ok(serde_yaml_ng::to_string(&doc)?)
}
