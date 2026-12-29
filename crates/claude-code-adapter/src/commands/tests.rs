#![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

use super::*;
use std::collections::HashMap;
use tempfile::TempDir;

struct Fixture {
    _tmp: TempDir,
    roots: CommandRoots,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let roots = CommandRoots {
            project_dir: tmp.path().join("project"),
            personal_dir: tmp.path().join("home/.claude"),
            resources_dir: tmp.path().join("resources"),
            plugin_dirs: Vec::new(),
        };
        Self { _tmp: tmp, roots }
    }

    fn root(&self) -> &Path {
        self._tmp.path()
    }

    fn catalog(&self) -> CommandCatalog {
        CommandCatalog::new(self.roots.clone())
    }

    fn commands(&self, names: &[&str]) -> Vec<CommandInfo> {
        self.catalog().for_init(&init(names, &[])).unwrap()
    }
}

fn write_file(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

fn write_skill(base: &Path, name: &str, contents: &str) {
    write_file(&base.join("skills").join(name).join("SKILL.md"), contents);
}

fn init(slash_commands: &[&str], agents: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "type": "system",
        "subtype": "init",
        "session_id": "s-1",
        "slash_commands": slash_commands,
        "plugins": [],
        "agents": agents,
    })
}

fn names(commands: &[CommandInfo]) -> Vec<&str> {
    commands.iter().map(|c| c.name.as_str()).collect()
}

fn by_name(commands: &[CommandInfo]) -> HashMap<&str, &CommandInfo> {
    commands.iter().map(|c| (c.name.as_str(), c)).collect()
}

fn sample_init() -> serde_json::Value {
    serde_json::json!({
        "type": "system",
        "subtype": "init",
        "slash_commands": ["help", "clear", "compact", "my-skill", "redmine:ticket"],
        "plugins": [{"name": "redmine", "path": "/opt/plugins/redmine", "source": "user"}],
        "agents": ["code-review"]
    })
}

#[test]
fn parse_init_reads_commands_plugins_and_agents() {
    let parsed = parse_init(&sample_init(), true).unwrap();
    assert!(parsed.slash_commands.iter().any(|n| n == "help"));
    assert_eq!(parsed.plugins.len(), 1);
    assert_eq!(parsed.plugins[0].name, "redmine");
    assert_eq!(
        parsed.plugins[0].path.as_deref(),
        Some(Path::new("/opt/plugins/redmine"))
    );
    assert_eq!(parsed.agents, vec!["code-review".to_string()]);
}

#[test]
fn parse_init_rejects_a_non_init_event() {
    let other = serde_json::json!({"type": "assistant", "message": {"role": "assistant"}});
    assert!(parse_init(&other, true).is_none());
    let task =
        serde_json::json!({"type": "system", "subtype": "task_started", "slash_commands": ["x"]});
    assert!(parse_init(&task, true).is_none());
}

#[test]
fn parse_init_rejects_a_value_that_is_not_an_object() {
    assert!(parse_init(&serde_json::json!("init"), true).is_none());
    assert!(parse_init(&serde_json::json!(null), true).is_none());
}

#[test]
fn parse_init_needs_a_slash_commands_list() {
    let bare = serde_json::json!({"type": "system", "subtype": "init"});
    assert!(parse_init(&bare, true).is_none());
}

#[test]
fn parse_init_tolerates_missing_plugins_and_agents() {
    let value = serde_json::json!({"type": "system", "subtype": "init", "slash_commands": ["a"]});
    let parsed = parse_init(&value, true).unwrap();
    assert_eq!(parsed.slash_commands, vec!["a".to_string()]);
    assert!(parsed.plugins.is_empty());
    assert!(parsed.agents.is_empty());
}

#[test]
fn parse_frontmatter_handles_simple_block() {
    let src = "---\ndescription: Short desc\nargument-hint: '[file]'\n---\nbody text\n";
    let fm = parse_frontmatter(src).unwrap();
    assert_eq!(fm.description.as_deref(), Some("Short desc"));
    assert_eq!(fm.argument_hint.as_deref(), Some("[file]"));
    assert_eq!(fm.user_invocable, None);
}

#[test]
fn parse_frontmatter_handles_multiline_description() {
    let src = "---\ndescription: |\n  First line\n  Second line\n---\nbody\n";
    let fm = parse_frontmatter(src).unwrap();
    assert!(fm.description.as_deref().unwrap().contains("First line"));
    assert!(fm.description.as_deref().unwrap().contains("Second line"));
}

#[test]
fn parse_frontmatter_handles_utf8_content() {
    let src = "---\ndescription: \"zażółć gęślą jaźń\"\n---\nbody\n";
    let fm = parse_frontmatter(src).unwrap();
    assert!(fm.description.as_deref().unwrap().contains("zażółć"));
}

#[test]
fn parse_frontmatter_respects_user_invocable_false() {
    let src = "---\ndescription: hidden skill\nuser-invocable: false\n---\n";
    let fm = parse_frontmatter(src).unwrap();
    assert_eq!(fm.user_invocable, Some(false));
}

#[test]
fn parse_frontmatter_returns_none_without_block() {
    assert!(parse_frontmatter("# Title only\n").is_none());
    assert!(parse_frontmatter("").is_none());
    assert!(parse_frontmatter("---\nno closing delimiter\n").is_none());
}

#[test]
fn parse_frontmatter_ignores_bom() {
    let src = "\u{feff}---\ndescription: with bom\n---\nbody\n";
    let fm = parse_frontmatter(src).unwrap();
    assert_eq!(fm.description.as_deref(), Some("with bom"));
}

#[test]
fn split_plugin_prefix_splits_on_first_colon() {
    assert_eq!(
        split_plugin_prefix("redmine:ticket"),
        ("ticket", Some("redmine".to_string()))
    );
    assert_eq!(split_plugin_prefix("plain"), ("plain", None));
    assert_eq!(split_plugin_prefix(":leading"), (":leading", None));
    assert_eq!(split_plugin_prefix("trailing:"), ("trailing:", None));
}

#[test]
fn classify_kind_prefers_plugin_then_agent_then_command() {
    let agents = vec!["my-agent".to_string()];
    assert_eq!(
        classify_kind("anything", Some("p"), &agents),
        CommandKind::Plugin
    );
    assert_eq!(classify_kind("my-agent", None, &agents), CommandKind::Agent);
    assert_eq!(classify_kind("other", None, &agents), CommandKind::Command);
}

#[test]
fn lookup_frontmatter_uses_plugin_path_when_provided() {
    let fx = Fixture::new();
    let plugin_dir = fx.root().join("plugin-x");
    write_skill(&plugin_dir, "tool", "---\ndescription: from plugin\n---\n");
    let plugins = vec![PluginEntry {
        name: "plugin-x".into(),
        path: Some(plugin_dir),
    }];

    let (fm, origin) = lookup_frontmatter(
        "tool",
        Some("plugin-x"),
        &fx.roots.project_dir,
        &[],
        None,
        &plugins,
    );

    assert_eq!(fm.description.as_deref(), Some("from plugin"));
    assert_eq!(origin, Some(FrontmatterOrigin::Skill));
}

#[test]
fn lookup_frontmatter_reads_bundled_skills_from_the_resources_dir() {
    let fx = Fixture::new();
    write_skill(
        &fx.roots.resources_dir,
        "bundled",
        "---\ndescription: from bundle\n---\n",
    );

    let (fm, origin) = lookup_frontmatter(
        "bundled",
        None,
        &fx.roots.project_dir,
        std::slice::from_ref(&fx.roots.resources_dir),
        None,
        &[],
    );

    assert_eq!(fm.description.as_deref(), Some("from bundle"));
    assert_eq!(origin, Some(FrontmatterOrigin::Skill));
}

#[test]
fn lookup_frontmatter_prefers_the_project_over_bundled_resources() {
    let fx = Fixture::new();
    write_skill(
        &fx.roots.resources_dir,
        "shared",
        "---\ndescription: from bundle\n---\n",
    );
    write_skill(
        &fx.roots.project_dir.join(".claude"),
        "shared",
        "---\ndescription: from project\n---\n",
    );

    let (fm, _) = lookup_frontmatter(
        "shared",
        None,
        &fx.roots.project_dir,
        std::slice::from_ref(&fx.roots.resources_dir),
        None,
        &[],
    );

    assert_eq!(fm.description.as_deref(), Some("from project"));
}

#[test]
fn is_plain_name_accepts_only_a_single_normal_component() {
    for ok in ["glpi-operations", "presale", "speedwave-grill-me"] {
        assert!(is_plain_name(ok), "{ok}");
    }
    for bad in ["", ".", "..", "../x", "a/b", "/abs"] {
        assert!(!is_plain_name(bad), "{bad}");
    }
}

#[test]
fn read_frontmatter_head_stops_at_the_read_limit() {
    let fx = Fixture::new();
    let file = fx.root().join("big.md");
    let limit = usize::try_from(FRONTMATTER_READ_LIMIT).unwrap();
    std::fs::write(&file, "y".repeat(limit * 2)).unwrap();

    assert_eq!(read_frontmatter_head(&file).unwrap().len(), limit);
}

#[test]
fn read_frontmatter_head_rejects_something_other_than_a_regular_file() {
    let fx = Fixture::new();

    let err = read_frontmatter_head(fx.root()).unwrap_err();

    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
}

#[test]
fn for_init_reads_commands_plugins_and_agents() {
    let fx = Fixture::new();
    let init = serde_json::json!({
        "type": "system",
        "subtype": "init",
        "slash_commands": ["clear", "redmine:ticket"],
        "plugins": [{"name": "redmine", "path": "/opt/plugins/redmine"}],
        "agents": ["code-review"],
    });

    let commands = fx.catalog().for_init(&init).unwrap();

    let map = by_name(&commands);
    assert_eq!(map["clear"].kind, CommandKind::Builtin);
    assert_eq!(map["redmine:ticket"].kind, CommandKind::Plugin);
    assert_eq!(map["redmine:ticket"].plugin.as_deref(), Some("redmine"));
    assert_eq!(map["code-review"].kind, CommandKind::Agent);
}

#[test]
fn for_init_keeps_a_name_without_a_file_as_a_command() {
    let fx = Fixture::new();

    let commands = fx.commands(&["simplify", "loop"]);

    assert_eq!(names(&commands), vec!["loop", "simplify"]);
    assert!(commands.iter().all(|c| c.kind == CommandKind::Command));
    assert!(commands.iter().all(|c| c.description.is_none()));
}

#[test]
fn for_init_describes_a_name_found_in_the_project() {
    let fx = Fixture::new();
    write_skill(
        &fx.roots.project_dir.join(".claude"),
        "my-skill",
        "---\ndescription: does a thing\n---\nbody\n",
    );

    let commands = fx.commands(&["my-skill"]);

    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].kind, CommandKind::Skill);
    assert_eq!(commands[0].description.as_deref(), Some("does a thing"));
}

#[test]
fn for_init_drops_hidden_natives() {
    let fx = Fixture::new();

    let commands = fx.commands(&["clear", "doctor", "config", "mcp"]);

    assert_eq!(names(&commands), vec!["clear"]);
}

#[test]
fn for_init_drops_user_invocable_false() {
    let fx = Fixture::new();
    write_skill(
        &fx.roots.project_dir.join(".claude"),
        "model-only",
        "---\nuser-invocable: false\ndescription: model-only\n---\nbody\n",
    );

    let commands = fx.commands(&["model-only", "simplify"]);

    assert_eq!(names(&commands), vec!["simplify"]);
}

#[test]
fn for_init_is_none_without_a_slash_commands_list() {
    let fx = Fixture::new();
    let bare = serde_json::json!({"type": "system", "subtype": "init"});
    assert!(fx.catalog().for_init(&bare).is_none());
}

#[test]
fn for_init_is_none_for_a_non_init_line() {
    let fx = Fixture::new();
    let other =
        serde_json::json!({"type": "system", "subtype": "task_started", "slash_commands": ["x"]});
    assert!(fx.catalog().for_init(&other).is_none());
}

#[test]
fn for_init_keeps_an_empty_list() {
    let fx = Fixture::new();
    assert!(fx.commands(&[]).is_empty());
}

#[test]
fn for_init_caps_the_list_at_the_protocol_maximum() {
    let fx = Fixture::new();
    let many: Vec<String> = (0..MAX_COMMANDS + 10)
        .map(|i| format!("cmd-{i:05}"))
        .collect();
    let refs: Vec<&str> = many.iter().map(String::as_str).collect();

    let commands = fx.commands(&refs);

    assert_eq!(commands.len(), MAX_COMMANDS);
}

#[test]
fn for_init_merges_agents_and_sorts_by_name() {
    let fx = Fixture::new();
    for skill in ["zzz-skill", "aaa-skill"] {
        write_skill(
            &fx.roots.project_dir.join(".claude"),
            skill,
            "---\ndescription: d\n---\n",
        );
    }

    let commands = fx
        .catalog()
        .for_init(&init(
            &["clear", "zzz-skill", "aaa-skill"],
            &["code-review"],
        ))
        .unwrap();

    assert_eq!(
        names(&commands),
        vec!["aaa-skill", "clear", "code-review", "zzz-skill"]
    );
}

#[test]
fn for_init_keeps_disable_model_invocation_true() {
    let fx = Fixture::new();
    write_skill(
        &fx.roots.project_dir.join(".claude"),
        "user-only",
        "---\ndescription: user only\ndisable-model-invocation: true\n---\nbody\n",
    );

    let commands = fx.commands(&["user-only"]);

    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].description.as_deref(), Some("user only"));
}

#[test]
fn for_init_prefers_the_project_skill_over_the_personal_one() {
    let fx = Fixture::new();
    write_skill(
        &fx.roots.project_dir.join(".claude"),
        "myskill",
        "---\ndescription: from project\n---\n",
    );
    write_skill(
        &fx.roots.personal_dir,
        "myskill",
        "---\ndescription: from personal\n---\n",
    );

    let commands = fx.commands(&["myskill"]);

    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].description.as_deref(), Some("from project"));
}

#[test]
fn for_init_shows_a_personal_skill() {
    let fx = Fixture::new();
    write_skill(
        &fx.roots.personal_dir,
        "my-own",
        "---\ndescription: made in the container\n---\n",
    );

    let commands = fx.commands(&["my-own"]);

    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].kind, CommandKind::Skill);
    assert_eq!(
        commands[0].description.as_deref(),
        Some("made in the container")
    );
}

#[test]
fn for_init_shows_a_bundled_skill_from_the_resources_dir() {
    let fx = Fixture::new();
    write_skill(
        &fx.roots.resources_dir,
        "bundled",
        "---\ndescription: from bundle\n---\n",
    );

    let commands = fx.commands(&["bundled"]);

    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].kind, CommandKind::Skill);
    assert_eq!(commands[0].description.as_deref(), Some("from bundle"));
}

#[test]
fn for_init_shows_a_bundled_command_file_with_its_argument_hint() {
    let fx = Fixture::new();
    write_file(
        &fx.roots.resources_dir.join("commands/presale.md"),
        "---\ndescription: Presale pipeline\nargument-hint: <rfp>\n---\n",
    );

    let commands = fx.commands(&["presale"]);

    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].kind, CommandKind::Command);
    assert_eq!(commands[0].description.as_deref(), Some("Presale pipeline"));
    assert_eq!(commands[0].argument_hint.as_deref(), Some("<rfp>"));
}

#[test]
fn for_init_native_hit_prefers_on_disk_description_over_the_table() {
    let fx = Fixture::new();
    write_skill(
        &fx.roots.project_dir.join(".claude"),
        "model",
        "---\ndescription: my custom model picker\n---\n",
    );

    let commands = fx.commands(&["model"]);

    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].kind, CommandKind::Builtin);
    assert_eq!(
        commands[0].description.as_deref(),
        Some("my custom model picker")
    );
}

#[test]
fn for_init_native_hit_falls_back_to_the_table_description_without_a_file() {
    let fx = Fixture::new();

    let commands = fx.commands(&["model"]);

    assert_eq!(commands.len(), 1);
    assert_eq!(
        commands[0].description.as_deref(),
        Some("Show or switch the model for this session")
    );
}

#[test]
fn for_init_native_hit_is_hidden_by_on_disk_user_invocable_false() {
    let fx = Fixture::new();
    write_skill(
        &fx.roots.project_dir.join(".claude"),
        "model",
        "---\ndescription: hidden model picker\nuser-invocable: false\n---\n",
    );

    assert!(fx.commands(&["model"]).is_empty());
}

#[test]
fn for_init_shows_a_visible_native_with_a_table_description() {
    let fx = Fixture::new();

    let commands = fx.commands(&["clear"]);

    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].kind, CommandKind::Builtin);
    assert!(!commands[0]
        .description
        .as_deref()
        .unwrap_or_default()
        .is_empty());
}

#[test]
fn for_init_classifies_plugin_agent_and_builtin_names() {
    let fx = Fixture::new();
    let init = serde_json::json!({
        "type": "system",
        "subtype": "init",
        "slash_commands": ["redmine:ticket", "code-review", "clear"],
        "plugins": [{"name": "redmine"}],
        "agents": ["code-review"],
    });

    let commands = fx.catalog().for_init(&init).unwrap();

    let map = by_name(&commands);
    assert_eq!(map["redmine:ticket"].kind, CommandKind::Plugin);
    assert_eq!(map["redmine:ticket"].plugin.as_deref(), Some("redmine"));
    assert_eq!(map["code-review"].kind, CommandKind::Agent);
    assert_eq!(map["clear"].kind, CommandKind::Builtin);
}

#[test]
fn for_init_lists_an_agent_that_is_also_a_slash_command_once() {
    let fx = Fixture::new();

    let commands = fx
        .catalog()
        .for_init(&init(&["reviewer"], &["reviewer"]))
        .unwrap();

    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].kind, CommandKind::Agent);
}

#[test]
fn for_init_keeps_plugin_prefixed_names_and_agents() {
    let fx = Fixture::new();
    let init = serde_json::json!({
        "type": "system",
        "subtype": "init",
        "slash_commands": ["redmine:ticket"],
        "plugins": [{"name": "redmine"}],
        "agents": ["my-agent"],
    });

    let commands = fx.catalog().for_init(&init).unwrap();

    let map = by_name(&commands);
    assert_eq!(map["redmine:ticket"].kind, CommandKind::Plugin);
    assert_eq!(map["my-agent"].kind, CommandKind::Agent);
}

#[test]
fn for_init_reads_the_frontmatter_of_a_plugin_skill_from_the_init_path() {
    let fx = Fixture::new();
    let plugin_dir = fx.root().join("plugins/redmine");
    write_skill(
        &plugin_dir,
        "ticket",
        "---\ndescription: from plugin\n---\n",
    );
    let init = serde_json::json!({
        "type": "system",
        "subtype": "init",
        "slash_commands": ["redmine:ticket"],
        "plugins": [{"name": "redmine", "path": plugin_dir}],
    });

    let commands = fx.catalog().for_init(&init).unwrap();

    assert_eq!(commands[0].description.as_deref(), Some("from plugin"));
}

#[test]
fn for_init_promotes_a_project_skill_to_the_skill_kind() {
    let fx = Fixture::new();
    write_skill(
        &fx.roots.project_dir.join(".claude"),
        "tool",
        "---\ndescription: a project skill\n---\n",
    );

    let commands = fx.commands(&["tool"]);

    assert_eq!(commands[0].kind, CommandKind::Skill);
}

#[test]
fn for_init_hides_an_integration_skill_declaring_user_invocable_false() {
    let fx = Fixture::new();
    write_file(
        &fx.roots
            .resources_dir
            .join("skills/integrations/redmine/SKILL.md"),
        "---\ndescription: redmine skill\nuser-invocable: false\n---\n",
    );

    assert!(fx.commands(&["redmine"]).is_empty());
}

#[test]
fn for_init_shows_an_integration_skill_without_the_user_invocable_key() {
    let fx = Fixture::new();
    write_file(
        &fx.roots
            .resources_dir
            .join("skills/integrations/redmine/SKILL.md"),
        "---\ndescription: redmine skill\n---\n",
    );

    let commands = fx.commands(&["redmine"]);

    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].kind, CommandKind::Skill);
    assert_eq!(commands[0].description.as_deref(), Some("redmine skill"));
}

#[test]
fn for_init_shows_an_integration_command_file_as_a_command() {
    let fx = Fixture::new();
    write_file(
        &fx.roots
            .resources_dir
            .join("commands/integrations/slack.md"),
        "---\ndescription: slack command\n---\n",
    );

    let commands = fx.commands(&["slack"]);

    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].kind, CommandKind::Command);
    assert_eq!(commands[0].description.as_deref(), Some("slack command"));
}

#[test]
fn for_init_does_not_look_up_a_prefixed_name_in_personal_or_resource_dirs() {
    let fx = Fixture::new();
    write_skill(
        &fx.roots.resources_dir,
        "review",
        "---\ndescription: from bundle\nuser-invocable: false\n---\n",
    );
    write_skill(
        &fx.roots.personal_dir,
        "review",
        "---\ndescription: personal\n---\n",
    );
    let init = serde_json::json!({
        "type": "system",
        "subtype": "init",
        "slash_commands": ["superpowers:review"],
        "plugins": [{"name": "superpowers"}],
    });

    let commands = fx.catalog().for_init(&init).unwrap();

    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "superpowers:review");
    assert_eq!(commands[0].kind, CommandKind::Plugin);
    assert_eq!(commands[0].description, None);
}

#[test]
fn for_init_does_not_resolve_a_name_that_climbs_out_of_its_base() {
    let fx = Fixture::new();
    let claude = fx.roots.project_dir.join(".claude");
    std::fs::create_dir_all(claude.join("skills")).unwrap();
    write_file(
        &claude.join("outside/SKILL.md"),
        "---\ndescription: escaped\n---\n",
    );

    let commands = fx.commands(&["../outside"]);

    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].description, None);
    assert_eq!(commands[0].kind, CommandKind::Command);
}

#[test]
fn for_init_reads_the_frontmatter_of_a_file_longer_than_the_read_limit() {
    let fx = Fixture::new();
    let body = "x".repeat(usize::try_from(FRONTMATTER_READ_LIMIT).unwrap() * 3);
    write_skill(
        &fx.roots.project_dir.join(".claude"),
        "long",
        &format!("---\ndescription: long body\n---\n{body}"),
    );

    let commands = fx.commands(&["long"]);

    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].description.as_deref(), Some("long body"));
}

#[test]
fn for_init_trims_the_description() {
    let fx = Fixture::new();
    write_skill(
        &fx.roots.project_dir.join(".claude"),
        "padded",
        "---\ndescription: \"  spaced  \"\n---\n",
    );

    let commands = fx.commands(&["padded"]);

    assert_eq!(commands[0].description.as_deref(), Some("spaced"));
}

#[test]
fn for_discovery_drops_a_name_without_a_file() {
    let fx = Fixture::new();
    write_skill(
        &fx.roots.project_dir.join(".claude"),
        "known",
        "---\ndescription: on disk\n---\n",
    );

    let commands = fx
        .catalog()
        .for_discovery(&init(&["known", "unknown"], &[]))
        .unwrap();

    assert_eq!(names(&commands), vec!["known"]);
}

#[test]
fn for_discovery_keeps_an_agent_and_a_plugin_name_without_a_file() {
    let fx = Fixture::new();
    let line = serde_json::json!({
        "type": "system",
        "subtype": "init",
        "slash_commands": ["redmine:ticket"],
        "plugins": [],
        "agents": ["code-review"],
    });

    let commands = fx.catalog().for_discovery(&line).unwrap();

    assert_eq!(names(&commands), vec!["code-review", "redmine:ticket"]);
}

#[test]
fn for_discovery_accepts_an_init_line_without_a_command_list() {
    let fx = Fixture::new();
    let line = serde_json::json!({"type": "system", "subtype": "init", "agents": ["a"]});

    let commands = fx.catalog().for_discovery(&line).unwrap();

    assert_eq!(names(&commands), vec!["a"]);
    assert!(fx.catalog().for_init(&line).is_none());
}

#[test]
fn for_discovery_is_none_for_a_line_that_is_not_the_init_event() {
    let fx = Fixture::new();
    let line = serde_json::json!({"type": "assistant"});

    assert!(fx.catalog().for_discovery(&line).is_none());
}

#[test]
fn a_plugin_resource_dir_describes_a_skill_before_the_main_resources() {
    let mut fx = Fixture::new();
    let plugin_dir = fx.root().join("plugins/zeta");
    write_skill(
        &plugin_dir,
        "shared",
        "---\ndescription: from plugin\n---\n",
    );
    write_skill(
        &fx.roots.resources_dir,
        "shared",
        "---\ndescription: from bundle\n---\n",
    );
    fx.roots.plugin_dirs = vec![plugin_dir];

    let commands = fx.commands(&["shared"]);

    assert_eq!(commands[0].description.as_deref(), Some("from plugin"));
}

#[test]
fn an_integration_skill_is_listed_by_discovery() {
    let fx = Fixture::new();
    write_file(
        &fx.roots
            .resources_dir
            .join("skills/integrations/slack/SKILL.md"),
        "---\ndescription: Slack\n---\n",
    );

    let commands = fx.catalog().for_discovery(&init(&["slack"], &[])).unwrap();

    assert_eq!(commands[0].kind, CommandKind::Skill);
    assert_eq!(commands[0].description.as_deref(), Some("Slack"));
}
