mod native;

use native::native_command;
use serde::Deserialize;
use speedwave_harness_protocol::{CommandInfo, CommandKind, MAX_COMMANDS};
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
    let obj = value.as_object()?;
    if obj.get("type")?.as_str()? != "system" {
        return None;
    }
    if obj.get("subtype")?.as_str()? != "init" {
        return None;
    }

    let slash_commands: Option<Vec<String>> = obj
        .get("slash_commands")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        });
    if require_commands && slash_commands.is_none() {
        return None;
    }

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

    Some(RawDiscovery {
        slash_commands: slash_commands.unwrap_or_default(),
        plugins,
        agents,
    })
}

fn enrich_with_dirs(
    raw: RawDiscovery,
    roots: &CommandRoots,
    unlisted: UnlistedNames,
) -> Vec<CommandInfo> {
    let project_dir = roots.project_dir.as_path();
    let personal_dir = roots.personal_dir.as_path();
    let resource_dirs: Vec<PathBuf> = roots
        .plugin_dirs
        .iter()
        .chain(std::iter::once(&roots.resources_dir))
        .cloned()
        .collect();
    let mut commands: Vec<CommandInfo> = Vec::new();

    for name in raw.slash_commands {
        let (clean_name, plugin) = split_plugin_prefix(&name);
        let is_agent = raw.agents.iter().any(|a| a == clean_name);
        let native = if plugin.is_none() && !is_agent {
            native_command(clean_name)
        } else {
            None
        };

        if let Some(native) = native {
            let (on_disk, _origin) = lookup_frontmatter(
                clean_name,
                None,
                project_dir,
                &[],
                Some(personal_dir),
                &raw.plugins,
            );
            if matches!(on_disk.user_invocable, Some(false)) {
                continue;
            }
            if native.show {
                let description = on_disk
                    .description
                    .map(|d| d.trim().to_string())
                    .or_else(|| Some(native.description.to_string()));
                commands.push(CommandInfo {
                    name: name.clone(),
                    description,
                    argument_hint: on_disk.argument_hint,
                    kind: native.badge,
                    plugin: None,
                });
            }
            continue;
        }

        let kind = classify_kind(clean_name, plugin.as_deref(), &raw.agents);
        let unprefixed = plugin.is_none();
        let (frontmatter, origin) = lookup_frontmatter(
            clean_name,
            plugin.as_deref(),
            project_dir,
            if unprefixed { &resource_dirs } else { &[] },
            unprefixed.then_some(personal_dir),
            &raw.plugins,
        );

        let (frontmatter, kind) = if plugin.is_some() || is_agent {
            (frontmatter, kind)
        } else if let Some(origin) = origin {
            (frontmatter, kind_for_origin(origin))
        } else if let Some((fm, origin)) =
            lookup_integration_frontmatter(clean_name, &roots.resources_dir)
        {
            (fm, kind_for_origin(origin))
        } else if unlisted == UnlistedNames::Keep {
            (frontmatter, kind)
        } else {
            continue;
        };

        if matches!(frontmatter.user_invocable, Some(false)) {
            continue;
        }

        commands.push(CommandInfo {
            name: name.clone(),
            description: frontmatter.description.map(|d| d.trim().to_string()),
            argument_hint: frontmatter.argument_hint,
            kind,
            plugin,
        });
    }

    for agent in raw.agents {
        if commands.iter().any(|c| c.name == agent) {
            continue;
        }
        commands.push(CommandInfo {
            name: agent,
            description: None,
            argument_hint: None,
            kind: CommandKind::Agent,
            plugin: None,
        });
    }

    commands.sort_by(|a, b| a.name.cmp(&b.name));
    commands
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
        return CommandKind::Plugin;
    }
    if agents.iter().any(|a| a == name) {
        return CommandKind::Agent;
    }
    CommandKind::Command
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
    for plugin_entry in plugins {
        if Some(plugin_entry.name.as_str()) == plugin {
            continue;
        }
        if let Some(path) = &plugin_entry.path {
            push_skill_candidates(path, name, &mut candidates);
        }
    }

    for (candidate, origin) in candidates {
        match read_frontmatter_head(&candidate) {
            Ok(contents) => {
                let frontmatter = parse_frontmatter(&contents).unwrap_or_default();
                return (frontmatter, Some(origin));
            }
            Err(err) => log_unreadable(&err),
        }
    }

    (SlashFrontmatter::default(), None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrontmatterOrigin {
    Skill,
    Command,
}

fn is_plain_name(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none()
}

fn read_frontmatter_head(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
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

    for (candidate, origin) in candidates {
        match read_frontmatter_head(&candidate) {
            Ok(contents) => {
                return Some((parse_frontmatter(&contents).unwrap_or_default(), origin));
            }
            Err(err) => log_unreadable(&err),
        }
    }

    None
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
    if first.trim() != "---" {
        return None;
    }
    let mut yaml = String::new();
    for line in lines {
        if line.trim() == "---" {
            return serde_yaml_ng::from_str::<SlashFrontmatter>(&yaml).ok();
        }
        yaml.push_str(line);
        yaml.push('\n');
    }
    None
}

#[cfg(test)]
mod tests;
