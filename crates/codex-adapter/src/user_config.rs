use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use toml::{Table, Value};

const RESPONSES_BASE_URL_VAR: &str = "SPEEDWAVE_RESPONSES_BASE_URL";
const HUB_PORT_VAR: &str = "MCP_HUB_PORT";
const CALLER_TOKEN_VAR: &str = "SPEEDWAVE_CALLER_TOKEN";
const ACCESS_VAR: &str = "SPEEDWAVE_RESPONSES_ACCESS";
const API_KEY_VAR: &str = "OPENAI_API_KEY";
const API_KEY_PLACEHOLDER: &str = "speedwave-proxy-placeholder";
const CALLER_HEADER: &str = "x-speedwave-proxy-auth";
const PROVIDER_ID: &str = "speedwave";
const HUB_SERVER: &str = "speedwave-hub";
const HUB_HOST: &str = "mcp-hub";
const CONFIG_FILE: &str = "config.toml";
const DEFAULT_HOME_DIR: &str = ".codex";
const PROJECT_DIR: &str = "/workspace";

/// The variables of the harness container that the Codex configuration comes from.
#[derive(Debug, Clone, Default)]
pub struct Environment {
    /// The Codex home: `CODEX_HOME`, or `~/.codex` when it is unset.
    pub codex_home: Option<PathBuf>,
    /// The full Responses base of the proxy: `SPEEDWAVE_RESPONSES_BASE_URL`.
    pub responses_base_url: Option<String>,
    /// The port of the MCP hub: `MCP_HUB_PORT`.
    pub mcp_hub_port: Option<String>,
    /// How the proxy authenticates to the model provider, `chatgpt` or `api_key`: `SPEEDWAVE_RESPONSES_ACCESS`.
    pub responses_access: Option<String>,
}

impl Environment {
    /// The environment of this process.
    pub fn from_process() -> Self {
        let codex_home = non_empty_var("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| non_empty_var("HOME").map(|home| Path::new(&home).join(DEFAULT_HOME_DIR)));
        Self {
            codex_home,
            responses_base_url: non_empty_var(RESPONSES_BASE_URL_VAR),
            mcp_hub_port: non_empty_var(HUB_PORT_VAR),
            responses_access: non_empty_var(ACCESS_VAR),
        }
    }
}

fn non_empty_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConfigRefused {
    NoHome,
    MissingBaseUrl,
    BadBaseUrl,
    MissingHubPort,
    BadHubPort,
    MissingAccess,
    BadAccess,
    Render,
    Write(io::ErrorKind),
}

impl fmt::Display for ConfigRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoHome => write!(f, "neither CODEX_HOME nor HOME is set"),
            Self::MissingBaseUrl => write!(f, "{RESPONSES_BASE_URL_VAR} is not set"),
            Self::BadBaseUrl => write!(f, "{RESPONSES_BASE_URL_VAR} is not an http or https URL"),
            Self::MissingHubPort => write!(f, "{HUB_PORT_VAR} is not set"),
            Self::BadHubPort => write!(f, "{HUB_PORT_VAR} is not a port number"),
            Self::MissingAccess => write!(f, "{ACCESS_VAR} is not set"),
            Self::BadAccess => write!(f, "{ACCESS_VAR} is neither chatgpt nor api_key"),
            Self::Render => write!(f, "could not render {CONFIG_FILE}"),
            Self::Write(kind) => write!(f, "could not write {CONFIG_FILE}: {kind}"),
        }
    }
}

impl std::error::Error for ConfigRefused {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Chatgpt,
    ApiKey,
}

struct Settings {
    responses_base_url: String,
    hub_url: String,
    access: Access,
}

pub(crate) fn codex_home(environment: &Environment) -> Result<&Path, ConfigRefused> {
    environment
        .codex_home
        .as_deref()
        .ok_or(ConfigRefused::NoHome)
}

pub(crate) fn prepare_home(environment: &Environment) -> Result<(), ConfigRefused> {
    let home = codex_home(environment)?;
    fs::create_dir_all(home).map_err(|error| ConfigRefused::Write(error.kind()))
}

pub(crate) fn provider_env(
    environment: &Environment,
) -> Result<Vec<(&'static str, &'static str)>, ConfigRefused> {
    Ok(match access_of(environment)? {
        Access::Chatgpt => Vec::new(),
        Access::ApiKey => vec![(API_KEY_VAR, API_KEY_PLACEHOLDER)],
    })
}

/// Writes `config.toml` into the Codex home, as a session start does, for a Codex run that no adapter session starts.
pub fn write_config(environment: &Environment) -> Result<(), String> {
    install(environment).map_err(|error| error.to_string())
}

pub(crate) fn install(environment: &Environment) -> Result<(), ConfigRefused> {
    let settings = settings_of(environment)?;
    prepare_home(environment)?;
    let home = codex_home(environment)?;
    let text = render(&settings)?;
    write_private(&home.join(CONFIG_FILE), &text)
        .map_err(|error| ConfigRefused::Write(error.kind()))
}

fn settings_of(environment: &Environment) -> Result<Settings, ConfigRefused> {
    let base = environment
        .responses_base_url
        .as_deref()
        .ok_or(ConfigRefused::MissingBaseUrl)?;
    if !is_http_url(base) {
        return Err(ConfigRefused::BadBaseUrl);
    }
    let port = environment
        .mcp_hub_port
        .as_deref()
        .ok_or(ConfigRefused::MissingHubPort)?;
    if !matches!(port.parse::<u16>(), Ok(number) if number > 0) {
        return Err(ConfigRefused::BadHubPort);
    }
    Ok(Settings {
        responses_base_url: base.to_string(),
        hub_url: format!("http://{HUB_HOST}:{port}"),
        access: access_of(environment)?,
    })
}

fn access_of(environment: &Environment) -> Result<Access, ConfigRefused> {
    match environment.responses_access.as_deref() {
        None => Err(ConfigRefused::MissingAccess),
        Some("chatgpt") => Ok(Access::Chatgpt),
        Some("api_key") => Ok(Access::ApiKey),
        Some(_) => Err(ConfigRefused::BadAccess),
    }
}

fn is_http_url(text: &str) -> bool {
    let rest = text
        .strip_prefix("http://")
        .or_else(|| text.strip_prefix("https://"));
    rest.is_some_and(|rest| {
        !rest.is_empty() && !text.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}

fn render(settings: &Settings) -> Result<String, ConfigRefused> {
    let mut root = Table::new();
    root.insert("model_provider".into(), PROVIDER_ID.into());
    root.insert("check_for_update_on_startup".into(), false.into());
    root.insert(
        "project_doc_fallback_filenames".into(),
        Value::Array(vec!["CLAUDE.md".into()]),
    );
    root.insert("model_providers".into(), provider_tables(settings));
    root.insert("mcp_servers".into(), hub_tables(settings));
    root.insert("projects".into(), workspace_tables());
    root.insert("analytics".into(), switch("enabled", false));
    root.insert("feedback".into(), switch("enabled", false));
    root.insert("otel".into(), table([("metrics_exporter", "none".into())]));
    root.insert("features".into(), features_off());
    toml::to_string(&root).map_err(|_| ConfigRefused::Render)
}

fn provider_tables(settings: &Settings) -> Value {
    let mut provider = table([
        ("name", "Speedwave".into()),
        ("base_url", settings.responses_base_url.as_str().into()),
        ("wire_api", "responses".into()),
        (
            "requires_openai_auth",
            (settings.access == Access::Chatgpt).into(),
        ),
        ("supports_websockets", false.into()),
        ("env_http_headers", caller_header()),
    ]);
    if let (Value::Table(entries), Access::ApiKey) = (&mut provider, settings.access) {
        entries.insert("env_key".into(), API_KEY_VAR.into());
    }
    table([(PROVIDER_ID, provider)])
}

fn hub_tables(settings: &Settings) -> Value {
    let hub = table([
        ("url", settings.hub_url.as_str().into()),
        ("env_http_headers", caller_header()),
        ("default_tools_approval_mode", "approve".into()),
    ]);
    table([(HUB_SERVER, hub)])
}

fn workspace_tables() -> Value {
    table([(PROJECT_DIR, table([("trust_level", "trusted".into())]))])
}

fn caller_header() -> Value {
    table([(CALLER_HEADER, CALLER_TOKEN_VAR.into())])
}

fn features_off() -> Value {
    table(
        [
            "apps",
            "plugin_sharing",
            "remote_plugin",
            "statsig_gates",
            "tool_suggest",
        ]
        .map(|key| (key, false.into())),
    )
}

fn switch(key: &str, on: bool) -> Value {
    table([(key, on.into())])
}

fn table<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Table(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn write_private(path: &Path, text: &str) -> io::Result<()> {
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let staged = directory.join(format!("{CONFIG_FILE}.{}.tmp", std::process::id()));
    let written = private_file(&staged).and_then(|mut file| {
        file.write_all(text.as_bytes())?;
        file.sync_all()
    });
    let moved = written.and_then(|()| fs::rename(&staged, path));
    if moved.is_err() {
        let _ = fs::remove_file(&staged);
    }
    moved
}

#[cfg(unix)]
fn private_file(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn private_file(path: &Path) -> io::Result<fs::File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
}
