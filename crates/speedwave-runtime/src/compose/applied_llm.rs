use super::llm::{self, LlmRoute};
use super::secret_slots::{CLAUDE_SERVICE, PROXY_SERVICE};
use crate::config::{LlmConfig, LlmProviderEntry, LlmProviderKind};
use crate::model_id::wire_model_id;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AppliedLlm {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claude: Option<ClaudeProvider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proxy: Option<ProxyRoutes>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ClaudeProvider {
    provider: Option<RenderedProvider>,
    proxied: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct RenderedProvider {
    configuration_id: String,
    kind: LlmProviderKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context_tokens: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ProxyRoutes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) anthropic: Option<LlmProviderKind>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) configurations: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) enum Container {
    AsConfigured,
    Unrecorded { routed_model: Option<String> },
    Recorded(AppliedLlm),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Access {
    ContainerEnvironment,
    OwnEnvironment,
    AfterApply,
}

impl Container {
    pub(super) fn access_to(&self, settings: &LlmConfig, target: &LlmProviderEntry) -> Access {
        match self {
            Self::Recorded(applied) => applied.access_to(settings, target),
            Self::Unrecorded { routed_model } if is_proxied(settings) => {
                let rendered_for_it = target.kind == LlmProviderKind::AnthropicApiKey
                    || self::routed_model(target) == *routed_model;
                access_of_the_default(rendered_for_it && is_default(settings, target))
            }
            Self::AsConfigured | Self::Unrecorded { .. } => {
                access_of_the_default(is_default(settings, target))
            }
        }
    }

    pub(super) fn passes_anthropic(&self, settings: &LlmConfig, kind: LlmProviderKind) -> bool {
        let running = match self {
            Self::Recorded(applied) => applied.proxy.as_ref().and_then(|proxy| proxy.anthropic),
            Self::AsConfigured | Self::Unrecorded { .. } => None,
        };
        let still_runs_a_subscription = kind == LlmProviderKind::AnthropicOauth
            && running == Some(LlmProviderKind::AnthropicOauth);
        kind == llm::anthropic_route_kind(settings) || still_runs_a_subscription
    }

    pub(crate) fn unrecorded_model(&self) -> Option<&str> {
        match self {
            Self::Unrecorded { routed_model } => routed_model.as_deref(),
            Self::AsConfigured | Self::Recorded(_) => None,
        }
    }
}

impl AppliedLlm {
    pub(super) fn rendered(llm: &LlmConfig, proxy: ProxyRoutes) -> Self {
        Self {
            claude: Some(ClaudeProvider {
                provider: llm.active_provider().map(RenderedProvider::of),
                proxied: !matches!(llm::llm_route(llm), Ok(LlmRoute::Direct)),
            }),
            proxy: Some(proxy),
        }
    }

    pub(crate) fn take(&mut self, service: &str, applied: Option<&Self>) {
        match service {
            CLAUDE_SERVICE => self.claude = applied.and_then(|applied| applied.claude.clone()),
            PROXY_SERVICE => self.proxy = applied.and_then(|applied| applied.proxy.clone()),
            _ => {}
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.claude.is_none() && self.proxy.is_none()
    }

    pub(crate) fn is_complete(&self) -> bool {
        self.claude.is_some() && self.proxy.is_some()
    }

    fn access_to(&self, settings: &LlmConfig, target: &LlmProviderEntry) -> Access {
        let proxied = is_proxied(settings);
        let claude = self.claude.as_ref();
        let same_route = claude.is_some_and(|claude| claude.proxied == proxied);
        let same_provider = claude.and_then(|claude| claude.provider.as_ref())
            == Some(&RenderedProvider::of(target));
        let reachable = !proxied || self.proxy.as_ref().is_some_and(|proxy| proxy.serve(target));
        if !same_route || !reachable {
            Access::AfterApply
        } else if same_provider && is_default(settings, target) {
            Access::ContainerEnvironment
        } else if proxied && target.kind != LlmProviderKind::AnthropicApiKey {
            Access::OwnEnvironment
        } else {
            Access::AfterApply
        }
    }
}

impl RenderedProvider {
    fn of(entry: &LlmProviderEntry) -> Self {
        let routed = !entry.kind.is_anthropic();
        Self {
            configuration_id: entry.id.clone(),
            kind: entry.kind,
            model: entry
                .model
                .as_deref()
                .map(str::trim)
                .filter(|model| routed && !model.is_empty())
                .map(str::to_string),
            context_tokens: entry.context_tokens.filter(|_| routed),
        }
    }
}

impl ProxyRoutes {
    fn serve(&self, target: &LlmProviderEntry) -> bool {
        if target.kind.is_anthropic() {
            self.anthropic == Some(target.kind)
        } else {
            self.configurations.contains(&target.id)
        }
    }
}

fn access_of_the_default(is_default: bool) -> Access {
    if is_default {
        Access::ContainerEnvironment
    } else {
        Access::OwnEnvironment
    }
}

fn is_proxied(settings: &LlmConfig) -> bool {
    matches!(llm::llm_route(settings), Ok(LlmRoute::Proxy))
}

pub(super) fn is_default(settings: &LlmConfig, target: &LlmProviderEntry) -> bool {
    settings
        .active_provider()
        .is_some_and(|entry| entry.id == target.id && entry.model == target.model)
}

pub(super) fn routed_model(target: &LlmProviderEntry) -> Option<String> {
    target
        .model
        .as_deref()
        .filter(|_| !target.kind.is_anthropic())
        .map(|model| wire_model_id(target.kind, &target.id, model))
}
