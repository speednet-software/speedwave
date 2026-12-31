use super::fingerprint::{self as fp, InputValues};
use super::secret_slots::{
    enabled_builtin_workers, enabled_plugin_workers, CLAUDE_SERVICE, HUB_SERVICE, PROXY_SERVICE,
};
use super::{llm, oauth_compat, proxy, workers, HostBridgesInfo, IMAGE_PLACEHOLDERS};
use crate::claude_managed::{proxy_address, ProxyAddress};
use crate::config::{ResolvedClaudeConfig, ResolvedIntegrationsConfig};
use crate::plugin::{self, PluginManifest};
use crate::resources::ContainerResources;
use crate::{build, bundle};
use speedwave_secret_store::{SecretName, SecretStore};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Copy)]
pub(super) struct Request<'a> {
    pub(super) data_dir: &'a Path,
    pub(super) project: &'a str,
    pub(super) project_dir: &'a str,
    pub(super) resolved: &'a ResolvedClaudeConfig,
    pub(super) integrations: &'a ResolvedIntegrationsConfig,
    pub(super) bridges: &'a HostBridgesInfo,
    pub(super) bundle: &'a bundle::BundleManifest,
}

pub(super) struct ComposeInputs<'a> {
    pub(super) request: Request<'a>,
    pub(super) image_tags: Vec<(&'static str, String)>,
    pub(super) verified_plugins: Vec<plugin::VerifiedPlugin>,
    pub(super) plugin_manifests: Vec<PluginManifest>,
    pub(super) proxy: proxy::ProjectProxyConfig,
    pub(super) proxy_digest: String,
    pub(super) policy_content: String,
    pub(super) access_content: String,
    pub(super) policy_digest: String,
    pub(super) claude_resources: ContainerResources,
    pub(super) llm_env: std::collections::HashMap<String, String>,
    pub(super) anthropic_key_present: bool,
    pub(super) mcp_os_port: Option<u16>,
    pub(super) browser_port: Option<u16>,
    pub(super) oauth_compat_ids: Vec<String>,
    pub(super) plugin_bearers: BTreeMap<String, String>,
    pub(super) credentials_digests: BTreeMap<String, String>,
    pub(super) values: InputValues,
}

pub(super) struct HostFacts {
    pub(super) gateway: String,
    pub(super) timezone: String,
}

pub(super) fn collect(request: Request<'_>) -> anyhow::Result<ComposeInputs<'_>> {
    let Request {
        data_dir,
        project,
        project_dir,
        resolved,
        integrations,
        bundle,
        ..
    } = request;
    crate::validation::validate_project_name(project)?;
    if !Path::new(project_dir).is_dir() {
        anyhow::bail!(
            "project directory '{project_dir}' for '{project}' no longer exists: \
             restore it or remove the project"
        );
    }
    let verified_plugins = plugin::list_verified_from_dir(&plugin::plugins_base_dir_in(data_dir))?;
    let plugin_manifests: Vec<PluginManifest> = verified_plugins
        .iter()
        .map(|vp| vp.manifest().clone())
        .collect();
    let image_tags = IMAGE_PLACEHOLDERS
        .iter()
        .map(|(placeholder, image)| Ok((*placeholder, bundle.image_tag(image)?)))
        .collect::<anyhow::Result<Vec<_>>>()?;

    let store = SecretStore::open(data_dir)?;
    let proxy = proxy::project_proxy_config_in(data_dir, project, resolved, integrations)?;
    let proxy_digest = proxy::collect_proxy_digest(&proxy.config.content, &store, project)?;

    let pii_policy = resolved
        .pii_policy
        .as_ref()
        .map_err(|e| anyhow::anyhow!("PII policy configuration is invalid: {e}"))?;
    let policy_content = crate::pii_policy::policy_config_content(pii_policy)?;
    let access_content = crate::access_policy::access_config_content(&resolved.access)?;
    let policy_digest = crate::pii_policy::policy_state_digest(&policy_content, &access_content);

    let llm_env = llm::claude_llm_plain_env(&resolved.llm)?;
    let anthropic_key_present = llm::anthropic_provider_active(&resolved.llm)
        && store.exists(&SecretName::anthropic_api_key(project)?);
    let mcp_os_port = workers::running_mcp_os_in(data_dir).map(|(port, _)| port);
    let browser_port = super::browser::wired_endpoint_port_in(data_dir, integrations);
    let oauth_compat_ids = oauth_compat::service_ids(integrations, &plugin_manifests);
    let plugin_bearers =
        workers::collect_plugin_bearers(&store, project, integrations, &plugin_manifests)?;

    let worker_services = worker_services(integrations, &plugin_manifests);
    let credentials_digests = workers::collect_credentials_digests(
        &store,
        project,
        &super::resolve_tokens_dir_in(data_dir, project),
        &worker_services,
        &plugin_manifests,
    )?;

    let mut inputs = ComposeInputs {
        request,
        image_tags,
        verified_plugins,
        plugin_manifests,
        proxy,
        proxy_digest,
        policy_content,
        access_content,
        policy_digest,
        claude_resources: crate::resources::claude_resources(
            crate::resources::resolved_vm_memory_gib(),
        ),
        llm_env,
        anthropic_key_present,
        mcp_os_port,
        browser_port,
        oauth_compat_ids,
        plugin_bearers,
        credentials_digests,
        values: InputValues::default(),
    };
    inputs.values = input_values(&inputs, &store, &worker_services)?;
    Ok(inputs)
}

pub(super) fn salt(store: &SecretStore, project: &str) -> anyhow::Result<String> {
    Ok(store
        .derive_existing_token(workers::DIGEST_PURPOSE, project, "fingerprint")?
        .map(|token| token.to_string())
        .unwrap_or_default())
}

fn worker_services(
    integrations: &ResolvedIntegrationsConfig,
    manifests: &[PluginManifest],
) -> Vec<String> {
    let builtin = enabled_builtin_workers(integrations).map(|svc| svc.compose_name.to_string());
    let plugins = enabled_plugin_workers(integrations, manifests).map(|worker| worker.compose_name);
    builtin.chain(plugins).collect()
}

fn input_values(
    inputs: &ComposeInputs<'_>,
    store: &SecretStore,
    worker_services: &[String],
) -> anyhow::Result<InputValues> {
    let request = inputs.request;
    let resolved = request.resolved;
    let mut values = InputValues::default();

    let mut shared = |name: &'static str, value: Vec<u8>| {
        values.shared.insert(name, value);
    };
    shared(fp::PII_POLICY, inputs.policy_content.clone().into_bytes());
    shared(fp::ACCESS_MODE, inputs.access_content.clone().into_bytes());
    shared(
        fp::PROXY_CONFIG,
        inputs.proxy.config.content.clone().into_bytes(),
    );
    shared(fp::LLM_KEYS, llm_keys(store, request.project)?);
    shared(fp::INTEGRATIONS, integrations(inputs).into_bytes());
    shared(fp::GIT_HOSTS, git_hosts(&inputs.proxy).into_bytes());
    shared(fp::LLM_PROVIDER, sorted_pairs(&inputs.llm_env).into_bytes());
    shared(fp::CLAUDE_ENV, sorted_pairs(&resolved.env).into_bytes());
    shared(fp::TELEMETRY, vec![u8::from(resolved.telemetry.any_locked)]);
    shared(
        fp::ORGANIZATION_SETTINGS,
        vec![u8::from(
            proxy_address(resolved) == ProxyAddress::ManagedSettings,
        )],
    );
    shared(
        fp::RESOURCES,
        resources(&inputs.claude_resources).into_bytes(),
    );
    shared(fp::MCP_OS, port_text(inputs.mcp_os_port).into_bytes());
    shared(fp::BROWSER, port_text(inputs.browser_port).into_bytes());

    for service in [CLAUDE_SERVICE, PROXY_SERVICE, HUB_SERVICE] {
        values.add_service(service);
    }
    let image_names = [
        (CLAUDE_SERVICE, build::IMAGE_CLAUDE),
        (PROXY_SERVICE, build::IMAGE_PROXY),
        (HUB_SERVICE, build::IMAGE_MCP_HUB),
    ];
    for (service, image) in image_names {
        values.add_owned(
            service,
            fp::IMAGE,
            request.bundle.image_tag(image)?.as_bytes(),
        );
    }
    for svc in enabled_builtin_workers(request.integrations) {
        values.add_service(svc.compose_name);
        let image = format!("speedwave-mcp-{}", svc.config_key);
        values.add_owned(
            svc.compose_name,
            fp::IMAGE,
            request.bundle.image_tag(&image)?.as_bytes(),
        );
    }
    for service in worker_services {
        values.add_service(service);
        if let Some(digest) = inputs.credentials_digests.get(service) {
            values.add_owned(service, fp::CREDENTIALS, digest.as_bytes());
        }
    }
    add_plugin_inputs(&mut values, inputs);
    Ok(values)
}

fn add_plugin_inputs(values: &mut InputValues, inputs: &ComposeInputs<'_>) {
    let integrations = inputs.request.integrations;
    for plugin in &inputs.verified_plugins {
        let manifest = plugin.manifest();
        if !integrations.is_plugin_enabled(manifest.config_key()) {
            continue;
        }
        let name = format!("{} {}", fp::PLUGIN_PREFIX, manifest.slug);
        let tag =
            plugin::effective_plugin_image_tag(manifest, plugin.tree_digest_hex(), plugin.dir());
        values.add_owned(CLAUDE_SERVICE, &name, plugin.tree_digest_hex().as_bytes());
        let Some(service_id) = manifest.service_id.as_deref() else {
            continue;
        };
        let worker = plugin::derive_compose_name(service_id);
        values.add_service(&worker);
        values.add_owned(&worker, &name, tag.as_bytes());
        if let Some(bridge) = inputs
            .request
            .bridges
            .bridges
            .iter()
            .find(|bridge| bridge.plugin_slug == manifest.slug)
        {
            let name = format!("{} {}", fp::BRIDGE_PREFIX, manifest.slug);
            let value = format!("{}\0{}", bridge.port, bridge.auth_token);
            values.add_owned(&worker, &name, value.as_bytes());
        }
    }
}

fn llm_keys(store: &SecretStore, project: &str) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    for (field, sealed) in store.sealed_service(project, super::LLM_TOKEN_SERVICE)? {
        out.extend_from_slice(field.as_bytes());
        out.push(0);
        out.extend_from_slice(&sealed);
        out.push(b'\n');
    }
    Ok(out)
}

fn integrations(inputs: &ComposeInputs<'_>) -> String {
    let integrations = inputs.request.integrations;
    let enabled = workers::enabled_hub_service_ids(integrations, &inputs.plugin_manifests);
    let disabled_os: Vec<&str> = crate::consts::TOGGLEABLE_OS_SERVICES
        .iter()
        .filter(|svc| {
            !integrations
                .is_os_service_enabled(svc.config_key)
                .unwrap_or(false)
        })
        .map(|svc| svc.config_key)
        .collect();
    format!("{}\0{}", enabled.join(","), disabled_os.join(","))
}

fn git_hosts(proxy: &proxy::ProjectProxyConfig) -> String {
    proxy
        .git_forges
        .iter()
        .map(|forge| forge.git_host.transport_form())
        .collect::<Vec<_>>()
        .join(",")
}

fn sorted_pairs(map: &std::collections::HashMap<String, String>) -> String {
    let mut pairs: Vec<String> = map.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    pairs.sort();
    pairs.concat()
}

fn resources(resources: &ContainerResources) -> String {
    format!(
        "{}/{}/{}/{:?}",
        resources.mem_mib, resources.cpus, resources.tmpfs_mib, resources.shm_mib
    )
}

fn port_text(port: Option<u16>) -> String {
    port.map(|p| p.to_string()).unwrap_or_default()
}
