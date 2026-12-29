mod native;

use native::native_command;

use serde::Deserialize;

use speedwave_harness_protocol::{CommandInfo, CommandKind, MAX_COMMANDS};

use std::io::Read;
use std::path::{Path, PathBuf};

const FRONTMATTER_READ_LIMIT: u64 = 64 * 1024;

#[derive(Debug, Clone)]
pub(crate) struct CommandRoots {
    pub(crate) project_dir: PathBuf,
    pub(crate) personal_dir: PathBuf,
    pub(crate) resources_dir: PathBuf,
    pub(crate) plugin_dirs: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub(crate) struct CommandCatalog {
    roots: CommandRoots,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnlistedNames {
    Drop,
    Keep,
}

impl CommandCatalog {
    pub(crate) fn new(roots: CommandRoots) -> Self {
        Self { roots }
    }

    pub(crate) fn for_init(&self, init: &serde_json::Value) -> Option<Vec<CommandInfo>> {
        let raw = parse_init(init, true)?;
        Some(self.listed(raw, UnlistedNames::Keep))
    }

    pub(crate) fn for_discovery(&self, line: &serde_json::Value) -> Option<Vec<CommandInfo>> {
        let raw = parse_init(line, false)?;
        Some(self.listed(raw, UnlistedNames::Drop))
    }

    fn listed(&self, raw: RawDiscovery, unlisted: UnlistedNames) -> Vec<CommandInfo> {
        let mut commands = enrich_with_dirs(raw, &self.roots, unlisted);
        commands.truncate(MAX_COMMANDS);
        commands
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct RawDiscovery {
    slash_commands: Vec<String>,
    plugins: Vec<PluginEntry>,
    agents: Vec<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct PluginEntry {
    name: String,
    path: Option<PathBuf>,
}

fn parse_init(value: &serde_json::Value, require_commands: bool) -> Option<RawDiscovery> {
    let obj = init_object(value)?;
    let slash_commands: Option<Vec<String>> = obj
        .get("slash_commands")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        });
    (!require_commands || slash_commands.is_some()).then(|| raw_discovery(obj, slash_commands))
}

fn init_object(value: &serde_json::Value) -> Option<&serde_json::Map<String, serde_json::Value>> {
    let obj = value.as_object()?;
    let is_init = obj.get("type")?.as_str()? == "system" && obj.get("subtype")?.as_str()? == "init";
    is_init.then_some(obj)
}

fn raw_discovery(
    obj: &serde_json::Map<String, serde_json::Value>,
    slash_commands: Option<Vec<String>>,
) -> RawDiscovery {
    let plugins = obj
        .get("plugins")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|plugin| {
                    let pobj = plugin.as_object()?;
                    let name = pobj.get("name")?.as_str()?.to_string();
                    let path = pobj.get("path").and_then(|p| p.as_str()).map(PathBuf::from);
                    Some(PluginEntry { name, path })
                })
                .collect()
        })
        .unwrap_or_default();

    let agents = obj
        .get("agents")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    RawDiscovery {
        slash_commands: slash_commands.unwrap_or_default(),
        plugins,
        agents,
    }
}

fn enrich_with_dirs(
    raw: RawDiscovery,
    roots: &CommandRoots,
    unlisted: UnlistedNames,
) -> Vec<CommandInfo> {
    let resource_dirs: Vec<PathBuf> = roots
        .plugin_dirs
        .iter()
        .chain(std::iter::once(&roots.resources_dir))
        .cloned()
        .collect();
    let mut commands: Vec<CommandInfo> = raw
        .slash_commands
        .iter()
        .filter_map(|name| command_info(name, &raw, roots, &resource_dirs, unlisted))
        .collect();

    for agent in raw.agents {
        if !commands.iter().any(|c| c.name == agent) {
            commands.push(CommandInfo {
                name: agent,
                description: None,
                argument_hint: None,
                kind: CommandKind::Agent,
                plugin: None,
            });
        }
    }

    commands.sort_by(|a, b| a.name.cmp(&b.name));
    commands
}

fn command_info(
    name: &str,
    raw: &RawDiscovery,
    roots: &CommandRoots,
    resource_dirs: &[PathBuf],
    unlisted: UnlistedNames,
) -> Option<CommandInfo> {
    let (clean_name, plugin) = split_plugin_prefix(name);
    let is_agent = raw.agents.iter().any(|a| a == clean_name);
    let native = if plugin.is_none() && !is_agent {
        native_command(clean_name)
    } else {
        None
    };
    match native {
        Some(native) => native_command_info(name, clean_name, native, raw, roots),
        None => listed_command_info(name, raw, roots, resource_dirs, unlisted),
    }
}

fn native_command_info(
    name: &str,
    clean_name: &str,
    native: &native::NativeSlashCommand,
    raw: &RawDiscovery,
    roots: &CommandRoots,
) -> Option<CommandInfo> {
    let (on_disk, _origin) = lookup_frontmatter(
        clean_name,
        None,
        roots.project_dir.as_path(),
        &[],
        Some(roots.personal_dir.as_path()),
        &raw.plugins,
    );
    let visible = !matches!(on_disk.user_invocable, Some(false)) && native.show;
    visible.then(|| {
        let description = on_disk
            .description
            .map(|d| d.trim().to_string())
            .or_else(|| Some(native.description.to_string()));
        CommandInfo {
            name: name.to_string(),
            description,
            argument_hint: on_disk.argument_hint,
            kind: native.badge,
            plugin: None,
        }
    })
}

fn listed_command_info(
    name: &str,
    raw: &RawDiscovery,
    roots: &CommandRoots,
    resource_dirs: &[PathBuf],
    unlisted: UnlistedNames,
) -> Option<CommandInfo> {
    let (clean_name, plugin) = split_plugin_prefix(name);
    let is_agent = raw.agents.iter().any(|a| a == clean_name);
    let kind = classify_kind(clean_name, plugin.as_deref(), &raw.agents);
    let unprefixed = plugin.is_none();
    let (frontmatter, origin) = lookup_frontmatter(
        clean_name,
        plugin.as_deref(),
        roots.project_dir.as_path(),
        if unprefixed { resource_dirs } else { &[] },
        unprefixed.then_some(roots.personal_dir.as_path()),
        &raw.plugins,
    );

    let resolved = if plugin.is_some() || is_agent {
        Some((frontmatter, kind))
    } else if let Some(origin) = origin {
        Some((frontmatter, kind_for_origin(origin)))
    } else if let Some((fm, origin)) =
        lookup_integration_frontmatter(clean_name, &roots.resources_dir)
    {
        Some((fm, kind_for_origin(origin)))
    } else if unlisted == UnlistedNames::Keep {
        Some((frontmatter, kind))
    } else {
        None
    };

    resolved
        .filter(|(frontmatter, _)| !matches!(frontmatter.user_invocable, Some(false)))
        .map(|(frontmatter, kind)| CommandInfo {
            name: name.to_string(),
            description: frontmatter.description.map(|d| d.trim().to_string()),
            argument_hint: frontmatter.argument_hint,
            kind,
            plugin,
        })
}

fn split_plugin_prefix(name: &str) -> (&str, Option<String>) {
    match name.split_once(':') {
        Some((plugin, bare)) if !plugin.is_empty() && !bare.is_empty() => {
            (bare, Some(plugin.to_string()))
        }
        _ => (name, None),
    }
}

fn classify_kind(name: &str, plugin: Option<&str>, agents: &[String]) -> CommandKind {
    if plugin.is_some() {
        CommandKind::Plugin
    } else if agents.iter().any(|a| a == name) {
        CommandKind::Agent
    } else {
        CommandKind::Command
    }
}

fn kind_for_origin(origin: FrontmatterOrigin) -> CommandKind {
    match origin {
        FrontmatterOrigin::Skill => CommandKind::Skill,
        FrontmatterOrigin::Command => CommandKind::Command,
    }
}

fn lookup_frontmatter(
    name: &str,
    plugin: Option<&str>,
    project_dir: &Path,
    resource_dirs: &[PathBuf],
    personal_dir: Option<&Path>,
    plugins: &[PluginEntry],
) -> (SlashFrontmatter, Option<FrontmatterOrigin>) {
    if !is_plain_name(name) {
        return (SlashFrontmatter::default(), None);
    }
    let mut candidates: Vec<(PathBuf, FrontmatterOrigin)> = Vec::new();

    for base in [
        project_dir.join(".claude"),
        project_dir.join("claude-resources"),
    ] {
        push_skill_candidates(&base, name, &mut candidates);
    }
    if let Some(personal) = personal_dir {
        push_skill_candidates(personal, name, &mut candidates);
    }
    for resource_dir in resource_dirs {
        push_skill_candidates(resource_dir, name, &mut candidates);
    }
    if let Some(plugin_name) = plugin {
        for plugin_entry in plugins.iter().filter(|p| p.name == plugin_name) {
            if let Some(path) = &plugin_entry.path {
                push_skill_candidates(path, name, &mut candidates);
            }
        }
    }
    for plugin_entry in plugins.iter().filter(|p| Some(p.name.as_str()) != plugin) {
        if let Some(path) = &plugin_entry.path {
            push_skill_candidates(path, name, &mut candidates);
        }
    }

    first_frontmatter(candidates).map_or(
        (SlashFrontmatter::default(), None),
        |(frontmatter, origin)| (frontmatter, Some(origin)),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrontmatterOrigin {
    Skill,
    Command,
}

fn push_skill_candidates(base: &Path, name: &str, out: &mut Vec<(PathBuf, FrontmatterOrigin)>) {
    out.push((
        base.join("skills").join(name).join("SKILL.md"),
        FrontmatterOrigin::Skill,
    ));
    out.push((
        base.join("commands").join(format!("{name}.md")),
        FrontmatterOrigin::Command,
    ));
}

fn lookup_integration_frontmatter(
    name: &str,
    resources_dir: &Path,
) -> Option<(SlashFrontmatter, FrontmatterOrigin)> {
    if !is_plain_name(name) {
        return None;
    }
    let candidates = [
        (
            resources_dir
                .join("skills")
                .join("integrations")
                .join(name)
                .join("SKILL.md"),
            FrontmatterOrigin::Skill,
        ),
        (
            resources_dir
                .join("commands")
                .join("integrations")
                .join(format!("{name}.md")),
            FrontmatterOrigin::Command,
        ),
    ];

    first_frontmatter(candidates)
}

fn is_plain_name(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none()
}

fn first_frontmatter(
    candidates: impl IntoIterator<Item = (PathBuf, FrontmatterOrigin)>,
) -> Option<(SlashFrontmatter, FrontmatterOrigin)> {
    candidates.into_iter().find_map(
        |(candidate, origin)| match read_frontmatter_head(&candidate) {
            Ok(contents) => Some((parse_frontmatter(&contents).unwrap_or_default(), origin)),
            Err(err) => {
                log_unreadable(&err);
                None
            }
        },
    )
}

fn read_frontmatter_head(path: &Path) -> std::io::Result<String> {
    if !std::fs::metadata(path)?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let mut head = Vec::new();
    std::fs::File::open(path)?
        .take(FRONTMATTER_READ_LIMIT)
        .read_to_end(&mut head)?;
    Ok(String::from_utf8_lossy(&head).into_owned())
}

fn log_unreadable(err: &std::io::Error) {
    if err.kind() != std::io::ErrorKind::NotFound {
        log::debug!("cannot read slash command frontmatter: {:?}", err.kind());
    }
}

#[derive(Debug, Default, Clone, Deserialize)]
struct SlashFrontmatter {
    description: Option<String>,
    #[serde(rename = "argument-hint")]
    argument_hint: Option<String>,
    #[serde(rename = "user-invocable")]
    user_invocable: Option<bool>,
}

fn parse_frontmatter(contents: &str) -> Option<SlashFrontmatter> {
    let trimmed = contents.trim_start_matches('\u{feff}');
    let mut lines = trimmed.lines();
    let first = lines.next()?;
    (first.trim() == "---")
        .then(|| frontmatter_yaml(lines))
        .flatten()
}

fn frontmatter_yaml<'a>(lines: impl Iterator<Item = &'a str>) -> Option<SlashFrontmatter> {
    let mut yaml = String::new();
    let mut closed = false;
    for line in lines {
        if line.trim() == "---" {
            closed = true;
            break;
        }
        yaml.push_str(line);
        yaml.push('\n');
    }
    closed
        .then(|| serde_yaml_ng::from_str::<SlashFrontmatter>(&yaml).ok())
        .flatten()
}

#[cfg(test)]
mod tests;
