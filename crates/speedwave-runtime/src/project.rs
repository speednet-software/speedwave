use crate::settings::{self, MachineSettings, RegisteredProject};
use crate::{bundle, compose, config, runtime, validation};
use std::path::Path;

fn cleanup_project_dirs_in(project: &str, data_dir: &Path) {
    let dirs = crate::consts::PROJECT_DATA_ROOTS
        .iter()
        .map(|root| data_dir.join(root.subdir).join(project))
        .chain(std::iter::once(compose::ide_lock_dir(data_dir, project)));
    for dir in dirs {
        if let Err(e) = std::fs::remove_dir_all(&dir) {
            if e.kind() != std::io::ErrorKind::NotFound {
                log::warn!(
                    "cleanup_project_dirs: failed to remove '{}': {e}",
                    dir.display()
                );
            }
        }
    }
    if let Err(e) = speedwave_secret_store::remove_project_secrets(data_dir, project) {
        log::warn!("cleanup_project_dirs: failed to remove the secrets of '{project}': {e}");
    }
}

fn init_project_dirs_in(project: &str, data_dir: &Path) -> anyhow::Result<()> {
    validation::validate_project_name(project)?;
    let tokens_root = data_dir.join("tokens").join(project);
    let mut dirs_to_create = vec![
        data_dir.join("compose").join(project),
        data_dir.join("context").join(project),
        data_dir
            .join(crate::consts::CLAUDE_HOME_SUBDIR)
            .join(project),
    ];
    for svc in crate::consts::TOGGLEABLE_MCP_SERVICES {
        if !svc.credential_files.is_empty() {
            dirs_to_create.push(tokens_root.join(svc.config_key));
        }
    }
    for dir in &dirs_to_create {
        create_dir_all_secure(dir)?;
    }
    Ok(())
}

fn create_dir_all_secure(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

fn save_compose_in(project: &str, yaml: &str, data_dir: &Path) -> anyhow::Result<()> {
    let path = data_dir.join("compose").join(project).join("compose.yml");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, yaml)?;
    Ok(())
}

/// then commit side-effects; a late write failure rolls back created dirs.
pub fn add_project(name: &str, dir: &str) -> anyhow::Result<()> {
    add_project_with_data_dir(name, dir, crate::consts::data_dir())
}

fn add_project_with_data_dir(name: &str, dir: &str, data_dir: &Path) -> anyhow::Result<()> {
    validation::validate_project_name(name)?;

    let dir_path = Path::new(dir);
    if !dir_path.is_absolute() {
        anyhow::bail!("Project directory must be an absolute path: {}", dir);
    }
    validation::reject_control_chars(dir, "Project directory")?;

    let (canonical, canonical_str) = match runtime::wsl::is_wsl_unc_path(dir) {
        Some(info) => {
            if !info.is_runtime_distro() {
                anyhow::bail!(crate::consts::wsl_other_distro_msg(&info.distro));
            }
            let translated = format!("/{}", info.rest);
            if runtime::wsl::is_root_path(Path::new(&translated)) {
                anyhow::bail!(
                    "Cannot use the WSL distribution root '{}' as a project directory. \
                     Choose a subdirectory like \\\\wsl.localhost\\{}\\projects\\<name>.",
                    dir,
                    crate::consts::wsl_distro_name()
                );
            }
            if !std::fs::metadata(dir_path)
                .map(|m| m.is_dir())
                .unwrap_or(false)
            {
                anyhow::bail!(
                    "Project directory does not exist or is not a directory: {}",
                    dir
                );
            }
            (dir_path.to_path_buf(), dir.to_string())
        }
        None => {
            let canonical = std::fs::canonicalize(dir_path)?;
            if !canonical.is_dir() {
                anyhow::bail!(
                    "Project directory does not exist or is not a directory: {}",
                    canonical.display()
                );
            }
            let lossy = canonical.to_string_lossy();
            let canonical_str =
                crate::engine_path::strip_extended_length_prefix(&lossy).to_string();
            let canonical = std::path::PathBuf::from(&canonical_str);
            (canonical, canonical_str)
        }
    };

    add_project_with_validated_dir(name, canonical, canonical_str, data_dir)
}

fn add_project_with_validated_dir(
    name: &str,
    canonical: std::path::PathBuf,
    canonical_str: String,
    data_dir: &Path,
) -> anyhow::Result<()> {
    check_unregistered(
        &settings::load_machine_in(data_dir)?.settings,
        name,
        &canonical,
        &canonical_str,
    )?;

    cleanup_project_dirs_in(name, data_dir);

    register_project(name, &canonical, &canonical_str, data_dir)?;
    let committed = render_new_project(name, &canonical_str, data_dir)
        .and_then(|yaml| commit_new_project(name, &yaml, data_dir));
    if committed.is_err() {
        if let Err(e) = unregister_project(name, data_dir) {
            log::warn!("add_project: failed to roll back the registration of '{name}': {e}");
        }
        cleanup_project_dirs_in(name, data_dir);
    }
    committed
}

fn check_unregistered(
    machine: &MachineSettings,
    name: &str,
    canonical: &Path,
    canonical_str: &str,
) -> anyhow::Result<()> {
    if machine.find_project(name).is_some() {
        anyhow::bail!("Project '{}' already exists", name);
    }

    if let Some(existing) = machine.projects.iter().find(|p| {
        if p.dir == canonical_str {
            return true;
        }
        if crate::runtime::wsl::is_wsl_unc(Path::new(&p.dir)) {
            return false;
        }
        std::fs::canonicalize(&p.dir)
            .map(|c| c == canonical)
            .unwrap_or(false)
    }) {
        anyhow::bail!(
            "Directory already registered as project '{}'",
            existing.name
        );
    }
    Ok(())
}

fn register_project(
    name: &str,
    canonical: &Path,
    canonical_str: &str,
    data_dir: &Path,
) -> anyhow::Result<()> {
    let mut registered = Ok(());
    settings::update_machine_in(data_dir, |machine| {
        registered = check_unregistered(machine, name, canonical, canonical_str).map(|()| {
            machine.projects.push(RegisteredProject {
                name: name.to_string(),
                dir: canonical_str.to_string(),
            });
            if machine.default_project.is_none() {
                machine.default_project = Some(name.to_string());
            }
        });
    })?;
    registered
}

fn unregister_project(name: &str, data_dir: &Path) -> Result<(), settings::SettingsError> {
    settings::update_machine_in(data_dir, |machine| drop_project(machine, name)).map(|_| ())
}

fn render_new_project(name: &str, canonical_str: &str, data_dir: &Path) -> anyhow::Result<String> {
    let (resolved, integrations) = config::resolve_project_config_in(data_dir, name)?;
    let rt = runtime::detect_runtime();
    let rt_ref: Option<&runtime::LockedRuntime> = if rt.is_available() { Some(&rt) } else { None };
    let host_bridges = compose::host_bridges_from_disk(name);
    let bundle_manifest = bundle::load_current_bundle_manifest()?;
    compose::render_compose_in(
        data_dir,
        name,
        canonical_str,
        &resolved,
        &integrations,
        rt_ref,
        compose::RenderInputs {
            bridges: &host_bridges,
            bundle_manifest: &bundle_manifest,
        },
    )
}

fn commit_new_project(name: &str, compose_yaml: &str, data_dir: &Path) -> anyhow::Result<()> {
    init_project_dirs_in(name, data_dir)
        .and_then(|()| save_compose_in(name, compose_yaml, data_dir))
}

/// Unregisters a project and cleans its Speedwave-managed dirs. Source tree on disk is not touched.
pub fn remove_project(name: &str) -> anyhow::Result<()> {
    remove_project_with_data_dir(name, crate::consts::data_dir())
}

/// Rejects a project name that is not registered.
pub fn check_registered(name: &str) -> anyhow::Result<()> {
    check_registered_in(name, crate::consts::data_dir())
}

/// Names of the registered projects.
pub fn registered_project_names() -> anyhow::Result<Vec<String>> {
    registered_names_in(crate::consts::data_dir())
}

/// Sets the default project.
pub fn set_default_project(name: &str) -> anyhow::Result<()> {
    set_default_project_in(name, crate::consts::data_dir())
}

/// Stores the registered projects in the given order.
pub fn reorder_projects(names: &[String]) -> anyhow::Result<()> {
    reorder_projects_in(names, crate::consts::data_dir())
}

fn remove_project_with_data_dir(name: &str, data_dir: &Path) -> anyhow::Result<()> {
    validation::validate_project_name(name)?;

    let mut removed = Ok(());
    settings::update_machine_in(data_dir, |machine| {
        removed = registered_position(machine, name).map(|_| drop_project(machine, name));
    })?;
    removed?;

    cleanup_project_dirs_in(name, data_dir);
    Ok(())
}

fn registered_names_in(data_dir: &Path) -> anyhow::Result<Vec<String>> {
    let machine = settings::load_machine_in(data_dir)?;
    Ok(machine
        .settings
        .projects
        .into_iter()
        .map(|p| p.name)
        .collect())
}

fn check_registered_in(name: &str, data_dir: &Path) -> anyhow::Result<()> {
    validation::validate_project_name(name)?;
    let machine = settings::load_machine_in(data_dir)?;
    registered_position(&machine.settings, name).map(|_| ())
}

fn set_default_project_in(name: &str, data_dir: &Path) -> anyhow::Result<()> {
    let mut chosen = Ok(());
    settings::update_machine_in(data_dir, |machine| {
        chosen = match machine.find_project(name) {
            Some(_) => {
                machine.default_project = Some(name.to_string());
                Ok(())
            }
            None => Err(anyhow::anyhow!("Project '{}' not found", name)),
        };
    })?;
    chosen
}

fn reorder_projects_in(names: &[String], data_dir: &Path) -> anyhow::Result<()> {
    let mut reordered = Ok(());
    settings::update_machine_in(data_dir, |machine| {
        reordered = ordered_projects(&machine.projects, names).map(|projects| {
            machine.projects = projects;
        });
    })?;
    reordered
}

fn ordered_projects(
    registered: &[RegisteredProject],
    names: &[String],
) -> anyhow::Result<Vec<RegisteredProject>> {
    let ordered: Vec<RegisteredProject> = names
        .iter()
        .filter_map(|name| registered.iter().find(|p| &p.name == name).cloned())
        .collect();
    let distinct: std::collections::HashSet<&String> = names.iter().collect();
    if ordered.len() != names.len()
        || distinct.len() != names.len()
        || names.len() != registered.len()
    {
        anyhow::bail!("project order must list every registered project exactly once");
    }
    Ok(ordered)
}

fn registered_position(machine: &MachineSettings, name: &str) -> anyhow::Result<usize> {
    machine
        .projects
        .iter()
        .position(|p| p.name == name)
        .ok_or_else(|| anyhow::anyhow!("Project '{}' not found", name))
}

fn drop_project(machine: &mut MachineSettings, name: &str) {
    machine.projects.retain(|p| p.name != name);
    if machine.default_project.as_deref() == Some(name) {
        machine.default_project = machine.projects.first().map(|p| p.name.clone());
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: panics on failure are the expected fixture behavior"
)]
mod tests {
    use super::*;
    use crate::settings::{load_machine_in, update_machine_in};

    #[test]
    fn rejects_invalid_project_name() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let project_dir = tmp.path().join("proj");
        std::fs::create_dir_all(&project_dir).unwrap();
        let dir = std::fs::canonicalize(&project_dir)
            .unwrap()
            .to_string_lossy()
            .to_string();
        let result = add_project_with_data_dir("", &dir, &data_dir);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("empty"));
    }

    #[test]
    fn rejects_relative_path() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let result = add_project_with_data_dir("myproject", "relative/path", &data_dir);
        assert!(result.is_err());
        assert!(
            result.unwrap_err().to_string().contains("absolute"),
            "should mention 'absolute'"
        );
    }

    #[test]
    fn rejects_control_chars_in_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let base = tmp.path().join("project").display().to_string();
        for injected in [
            format!("{base}\n      - /:/host:ro\n      - /tmp/payload"),
            format!("{base}\rx"),
            format!("{base}\0x"),
        ] {
            let result = add_project_with_data_dir("myproject", &injected, &data_dir);
            assert!(result.is_err(), "must reject control char in {injected:?}");
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("control characters"),
                "should mention 'control characters'"
            );
        }
    }

    #[test]
    fn rejects_nonexistent_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let result = add_project_with_data_dir(
            "myproject",
            "/nonexistent/path/that/does/not/exist",
            &data_dir,
        );
        assert!(result.is_err());
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn add_project_without_llm_provider_renders_compose() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let project_dir = tmp.path().join("proj");
        std::fs::create_dir_all(&project_dir).unwrap();
        let dir = std::fs::canonicalize(&project_dir)
            .unwrap()
            .to_string_lossy()
            .to_string();

        add_project_with_data_dir("myproject", &dir, &data_dir).unwrap();

        let machine = registry(&data_dir);
        assert!(machine.find_project("myproject").is_some());
        assert_eq!(machine.default_project.as_deref(), Some("myproject"));
        assert!(
            data_dir
                .join("compose")
                .join("myproject")
                .join("compose.yml")
                .is_file(),
            "compose.yml must be written without a provider"
        );
    }

    fn registry(data_dir: &Path) -> MachineSettings {
        load_machine_in(data_dir).unwrap().settings
    }

    fn add_registered(
        name: &str,
        canonical: std::path::PathBuf,
        canonical_str: String,
        data_dir: &Path,
    ) -> anyhow::Result<()> {
        register_project(name, &canonical, &canonical_str, data_dir)?;
        init_project_dirs_in(name, data_dir)
    }

    #[test]
    fn a_committed_project_has_its_registry_entry_and_compose_file() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        register(
            &data_dir,
            Some("existing"),
            &[("existing", "/work/existing")],
        );

        register_project(
            "newproj",
            Path::new("/work/newproj"),
            "/work/newproj",
            &data_dir,
        )
        .unwrap();
        commit_new_project("newproj", "services: {}\n", &data_dir).unwrap();

        let machine = registry(&data_dir);
        assert_eq!(machine.default_project.as_deref(), Some("existing"));
        assert!(machine.find_project("newproj").is_some());
        assert_eq!(
            std::fs::read_to_string(data_dir.join("compose").join("newproj").join("compose.yml"))
                .unwrap(),
            "services: {}\n"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_failing_add_rolls_back_the_registry_entry_and_the_project_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let existing = tmp.path().join("existing");
        let fresh = tmp.path().join("fresh");
        std::fs::create_dir_all(&existing).unwrap();
        std::fs::create_dir_all(&fresh).unwrap();
        let existing_dir = std::fs::canonicalize(&existing).unwrap();
        let canonical = std::fs::canonicalize(&fresh).unwrap();
        register(
            &data_dir,
            Some("existing"),
            &[("existing", &existing_dir.to_string_lossy())],
        );
        std::fs::write(data_dir.join("compose"), b"not a directory").unwrap();

        add_project_with_validated_dir(
            "newproj",
            canonical.clone(),
            canonical.to_string_lossy().to_string(),
            &data_dir,
        )
        .unwrap_err();

        let machine = registry(&data_dir);
        assert!(machine.find_project("newproj").is_none());
        assert_eq!(machine.projects.len(), 1);
        assert_eq!(
            machine.default_project.as_deref(),
            Some("existing"),
            "a failed add must not leave the new project as the default"
        );
        assert!(!data_dir.join("projects").join("newproj").exists());
        assert!(!data_dir.join("context").join("newproj").exists());
    }

    #[test]
    fn cleanup_project_dirs_is_safe_on_missing_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        cleanup_project_dirs_in("nonexistent-test-project-xyz", &data_dir);
    }

    #[test]
    fn removing_a_project_removes_its_chat_history_and_managed_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        for subdir in [
            crate::consts::CHAT_HISTORY_SUBDIR,
            crate::consts::CLAUDE_MANAGED_SUBDIR,
        ] {
            for project in ["gone", "kept"] {
                let dir = data_dir.join(subdir).join(project);
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("data.json"), "{}").unwrap();
            }
        }

        cleanup_project_dirs_in("gone", &data_dir);

        for subdir in [
            crate::consts::CHAT_HISTORY_SUBDIR,
            crate::consts::CLAUDE_MANAGED_SUBDIR,
        ] {
            assert!(!data_dir.join(subdir).join("gone").exists());
            assert!(data_dir
                .join(subdir)
                .join("kept")
                .join("data.json")
                .exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn init_project_dirs_creates_with_mode_0o700() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        init_project_dirs_in("modecheck", &data_dir).unwrap();

        let mut dirs = vec![
            data_dir.join("compose").join("modecheck"),
            data_dir.join("context").join("modecheck"),
            data_dir
                .join(crate::consts::CLAUDE_HOME_SUBDIR)
                .join("modecheck"),
        ];
        for svc in crate::consts::TOGGLEABLE_MCP_SERVICES {
            if !svc.credential_files.is_empty() {
                dirs.push(
                    data_dir
                        .join("tokens")
                        .join("modecheck")
                        .join(svc.config_key),
                );
            }
        }
        assert!(
            dirs.iter().any(|d| d.ends_with("modecheck/github")),
            "github token dir must be among the created dirs"
        );
        assert!(
            dirs.iter().any(|d| d.ends_with("modecheck/atlassian")),
            "atlassian token dir must be among the created dirs"
        );
        for dir in &dirs {
            let mode = std::fs::metadata(dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(
                mode,
                0o700,
                "{} created with {:#05o}, expected 0o700",
                dir.display(),
                mode
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn create_dir_all_secure_leaves_existing_dir_perms_alone() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("preexisting");
        std::fs::create_dir_all(&parent).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();

        create_dir_all_secure(&parent).unwrap();
        let mode = std::fs::metadata(&parent).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o755,
            "create_dir_all_secure must not chmod existing dirs"
        );
    }

    #[test]
    fn duplicate_name_detected() {
        let tmp = tempfile::tempdir().unwrap();

        let project_dir = tmp.path().join("existing-dir");
        std::fs::create_dir_all(&project_dir).unwrap();
        let canonical_dir = std::fs::canonicalize(&project_dir).unwrap();

        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        register(
            &data_dir,
            Some("existing"),
            &[("existing", &canonical_dir.to_string_lossy())],
        );

        let other_dir = tmp.path().join("other-dir");
        std::fs::create_dir_all(&other_dir).unwrap();
        let canonical_other = std::fs::canonicalize(&other_dir).unwrap();

        let result =
            add_project_with_data_dir("existing", &canonical_other.to_string_lossy(), &data_dir);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("already exists"),
            "expected 'already exists' error, got: {err}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn add_project_precleans_stale_dirs_from_same_name() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let project_dir = tmp.path().join("proj");
        std::fs::create_dir_all(&project_dir).unwrap();
        let dir = std::fs::canonicalize(&project_dir)
            .unwrap()
            .to_string_lossy()
            .to_string();

        let usage_file = data_dir
            .join("usage")
            .join("stale-project")
            .join("proxy")
            .join("usage.jsonl");
        std::fs::create_dir_all(usage_file.parent().unwrap()).unwrap();
        std::fs::write(&usage_file, b"{}").unwrap();
        let claude_home_file = data_dir
            .join(crate::consts::CLAUDE_HOME_SUBDIR)
            .join("stale-project")
            .join("x");
        std::fs::create_dir_all(claude_home_file.parent().unwrap()).unwrap();
        std::fs::write(&claude_home_file, b"stale").unwrap();

        add_project_with_data_dir("stale-project", &dir, &data_dir).unwrap();

        assert!(
            !usage_file.exists(),
            "stale usage artifact must be pre-cleaned before re-adding the same name"
        );
        assert!(
            !claude_home_file.exists(),
            "stale claude-home artifact must be pre-cleaned before re-adding the same name"
        );
    }

    #[test]
    fn duplicate_name_add_does_not_delete_existing_project_dirs() {
        let tmp = tempfile::tempdir().unwrap();

        let project_dir = tmp.path().join("existing-dir");
        std::fs::create_dir_all(&project_dir).unwrap();
        let canonical_dir = std::fs::canonicalize(&project_dir).unwrap();

        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        register(
            &data_dir,
            Some("existing"),
            &[("existing", &canonical_dir.to_string_lossy())],
        );

        let usage_file = data_dir
            .join("usage")
            .join("existing")
            .join("proxy")
            .join("usage.jsonl");
        std::fs::create_dir_all(usage_file.parent().unwrap()).unwrap();
        std::fs::write(&usage_file, b"{}").unwrap();
        let claude_home_file = data_dir
            .join(crate::consts::CLAUDE_HOME_SUBDIR)
            .join("existing")
            .join("x");
        std::fs::create_dir_all(claude_home_file.parent().unwrap()).unwrap();
        std::fs::write(&claude_home_file, b"keep-me").unwrap();

        let other_dir = tmp.path().join("other-dir");
        std::fs::create_dir_all(&other_dir).unwrap();
        let canonical_other = std::fs::canonicalize(&other_dir).unwrap();

        let result =
            add_project_with_data_dir("existing", &canonical_other.to_string_lossy(), &data_dir);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("already exists"),
            "expected 'already exists' error, got: {err}"
        );

        assert!(
            usage_file.exists(),
            "duplicate-name add must NOT delete the existing project's usage artifacts"
        );
        assert!(
            claude_home_file.exists(),
            "duplicate-name add must NOT delete the existing project's claude-home artifacts"
        );
    }

    #[test]
    fn duplicate_path_detected() {
        let tmp = tempfile::tempdir().unwrap();

        let project_dir = tmp.path().join("shared-dir");
        std::fs::create_dir_all(&project_dir).unwrap();
        let canonical_raw = std::fs::canonicalize(&project_dir).unwrap();
        let canonical_lossy = canonical_raw.to_string_lossy();
        let canonical_dir = std::path::PathBuf::from(
            crate::engine_path::strip_extended_length_prefix(&canonical_lossy),
        );

        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        register(
            &data_dir,
            None,
            &[("first", &canonical_dir.to_string_lossy())],
        );

        let result =
            add_project_with_data_dir("second", &canonical_dir.to_string_lossy(), &data_dir);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("already registered"),
            "expected 'already registered' error, got: {err}"
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn stored_wsl_unc_dir_is_never_canonicalized_and_does_not_false_match() {
        let tmp = tempfile::tempdir().unwrap();
        let new_dir = tmp.path().join("fresh-project");
        std::fs::create_dir_all(&new_dir).unwrap();
        let canonical_new = std::fs::canonicalize(&new_dir).unwrap();

        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        register(
            &data_dir,
            None,
            &[("unc-project", r"\\wsl.localhost\Speedwave\home\user\repo")],
        );

        let result =
            add_project_with_data_dir("fresh", &canonical_new.to_string_lossy(), &data_dir);
        assert!(result.is_ok(), "UNC entry must not false-match: {result:?}");
    }

    #[test]
    fn a_slash_wsl_unc_dir_gets_copy_advice_everywhere_and_a_backslash_one_only_on_windows() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        for dir in [
            r"\\wsl.localhost\Ubuntu\home\luke\foo",
            "//wsl.localhost/Ubuntu/home/luke/foo",
            "//wsl$/Ubuntu/home/luke/foo",
        ] {
            let err = add_project_with_data_dir("myproject", dir, &data_dir)
                .unwrap_err()
                .to_string();
            let expected = if cfg!(windows) || !dir.starts_with('\\') {
                "Copy-Item"
            } else {
                "must be an absolute path"
            };
            assert!(err.contains(expected), "{dir}: {err}");
        }
        let root = format!("//wsl.localhost/{}/", crate::consts::wsl_distro_name());
        let err = add_project_with_data_dir("myproject", &root, &data_dir)
            .unwrap_err()
            .to_string();
        assert!(err.contains("WSL distribution root"), "{err}");
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_stored_wsl_unc_dir_with_forward_slashes_does_not_false_match() {
        let tmp = tempfile::tempdir().unwrap();
        let new_dir = tmp.path().join("fresh-project");
        std::fs::create_dir_all(&new_dir).unwrap();
        let canonical_new = std::fs::canonicalize(&new_dir).unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        register(
            &data_dir,
            None,
            &[("unc-project", "//wsl.localhost/Speedwave/home/user/repo")],
        );
        let result =
            add_project_with_data_dir("fresh", &canonical_new.to_string_lossy(), &data_dir);
        assert!(result.is_ok(), "{result:?}");
    }

    #[cfg(unix)]
    #[test]
    #[serial_test::serial(host_addressing)]
    fn rollback_cleans_up_dirs_on_config_save_failure() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();

        let project_dir = tmp.path().join("myproject-dir");
        std::fs::create_dir_all(&project_dir).unwrap();
        let canonical_dir = std::fs::canonicalize(&project_dir).unwrap();

        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        for sub in &["compose", "context", crate::consts::CLAUDE_HOME_SUBDIR] {
            std::fs::create_dir_all(data_dir.join(sub)).unwrap();
        }
        std::fs::create_dir_all(data_dir.join("tokens").join("rollback-test")).unwrap();

        let mut perms = std::fs::metadata(&data_dir).unwrap().permissions();
        perms.set_mode(0o555);
        std::fs::set_permissions(&data_dir, perms).unwrap();

        let result =
            add_project_with_data_dir("rollback-test", &canonical_dir.to_string_lossy(), &data_dir);

        let mut restore = std::fs::metadata(&data_dir).unwrap().permissions();
        restore.set_mode(0o755);
        std::fs::set_permissions(&data_dir, restore).unwrap();

        assert!(
            result.is_err(),
            "should fail because config write is blocked"
        );

        for sub in &[
            "tokens",
            "compose",
            "context",
            crate::consts::CLAUDE_HOME_SUBDIR,
        ] {
            let dir = data_dir.join(sub).join("rollback-test");
            assert!(
                !dir.exists(),
                "rollback should have removed '{}' but it still exists",
                dir.display()
            );
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn rejects_wsl_unc_other_distro_with_helpful_message() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let result = add_project_with_data_dir(
            "myproject",
            r"\\wsl.localhost\Ubuntu\home\luke\foo",
            &data_dir,
        );
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("Ubuntu"),
            "should mention other distro, got: {err}"
        );
        assert!(
            err.contains(crate::consts::wsl_distro_name()),
            "should mention runtime distro, got: {err}"
        );
        assert!(
            err.contains("Copy-Item"),
            "should suggest PowerShell Copy-Item, got: {err}"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn rejects_wsl_unc_bare_root_distro() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let unc = format!(r"\\wsl.localhost\{}\", crate::consts::wsl_distro_name());
        let result = add_project_with_data_dir("myproject", &unc, &data_dir);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("WSL distribution root"),
            "should reject root with explicit message, got: {err}"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn rejects_wsl_unc_bare_root_no_trailing_slash() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let unc = format!(r"\\wsl.localhost\{}", crate::consts::wsl_distro_name());
        let result = add_project_with_data_dir("myproject", &unc, &data_dir);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("WSL distribution root"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn rejects_wsl_unc_runtime_distro_nonexistent_subdir() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let unc = format!(
            r"\\wsl.localhost\{}\projects\definitely-not-a-real-folder-xyz",
            crate::consts::wsl_distro_name()
        );
        let result = add_project_with_data_dir("myproject", &unc, &data_dir);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("does not exist"),
            "should report missing dir, got: {err}"
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn add_project_unc_rejected_on_unix_via_absolute_check() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let result = add_project_with_data_dir(
            "unix-unc",
            r"\\wsl.localhost\Speedwave\projects\foo",
            &data_dir,
        );
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("absolute path"),
            "expected 'absolute path' bail on Unix for UNC input, got: {err}"
        );
        assert!(
            !err.contains("WSL distribution"),
            "UNC dispatch must not fire on Unix, got: {err}"
        );
        assert!(
            !err.contains("Malformed WSL UNC"),
            "UNC dispatch must not fire on Unix, got: {err}"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn add_project_dispatch_routes_unc_through_metadata_not_canonicalize() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let unc_input = format!(
            r"\\wsl.localhost\{}\projects\nonexistent-dispatch-test-xyz-abc-123",
            crate::consts::wsl_distro_name()
        );
        let result = add_project_with_data_dir("dispatch-test", &unc_input, &data_dir);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("does not exist or is not a directory"),
            "expected UNC-branch 'does not exist' bail, got: {err}"
        );
        assert!(
            err.contains(&unc_input),
            "error should echo the raw UNC input (proving canonicalize was \
             skipped), got: {err}"
        );
    }

    #[test]
    fn a_unc_style_canonical_dir_is_registered_verbatim() {
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();
        let canonical = std::fs::canonicalize(&project_dir).unwrap();
        let unc_canonical_str = format!(
            r"\\wsl.localhost\{}\projects\foo",
            crate::consts::wsl_distro_name()
        );

        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        add_registered(
            "luke-helm",
            canonical.clone(),
            unc_canonical_str.clone(),
            &data_dir,
        )
        .unwrap();

        let machine = registry(&data_dir);
        let entry = machine
            .find_project("luke-helm")
            .expect("project must be registered");
        assert_eq!(entry.dir, unc_canonical_str);
        assert_eq!(machine.default_project.as_deref(), Some("luke-helm"));
        assert!(data_dir.join("compose").join("luke-helm").is_dir());
        assert!(data_dir
            .join(crate::consts::CLAUDE_HOME_SUBDIR)
            .join("luke-helm")
            .is_dir());
    }

    #[test]
    fn remove_project_happy_path() {
        let tmp = tempfile::tempdir().unwrap();
        let dir_a = tmp.path().join("a");
        let dir_b = tmp.path().join("b");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let canon_a = std::fs::canonicalize(&dir_a).unwrap();
        let canon_b = std::fs::canonicalize(&dir_b).unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        add_registered(
            "alpha",
            canon_a.clone(),
            canon_a.to_string_lossy().to_string(),
            &data_dir,
        )
        .unwrap();
        add_registered(
            "beta",
            canon_b.clone(),
            canon_b.to_string_lossy().to_string(),
            &data_dir,
        )
        .unwrap();

        for sub in &[
            "policies",
            "proxy",
            "snapshots",
            crate::consts::OAUTH_SUBDIR,
        ] {
            let d = data_dir.join(sub).join("alpha");
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("secret"), b"x").unwrap();
        }
        let store = speedwave_secret_store::SecretStore::open(&data_dir).unwrap();
        let alpha_secret =
            speedwave_secret_store::SecretName::integration("alpha", "slack", "token").unwrap();
        let beta_secret =
            speedwave_secret_store::SecretName::integration("beta", "slack", "token").unwrap();
        store.write(&alpha_secret, "x").unwrap();
        store.write(&beta_secret, "x").unwrap();

        settings::update_in(&data_dir, "alpha", |s| s.read_only = true).unwrap();
        assert!(data_dir.join("projects").join("alpha").is_dir());

        remove_project_with_data_dir("alpha", &data_dir).unwrap();

        let machine = registry(&data_dir);
        assert!(machine.find_project("alpha").is_none());
        assert_eq!(machine.default_project.as_deref(), Some("beta"));
        for sub in &[
            "tokens",
            "compose",
            "context",
            crate::consts::CLAUDE_HOME_SUBDIR,
            "policies",
            "proxy",
            "snapshots",
            crate::consts::OAUTH_SUBDIR,
            "projects",
        ] {
            assert!(
                !data_dir.join(sub).join("alpha").exists(),
                "subdir '{sub}/alpha' must be cleaned up"
            );
        }
        assert!(!store.exists(&alpha_secret));
        assert!(store.exists(&beta_secret));
        assert!(dir_a.exists(), "user's source tree must NOT be deleted");
    }

    #[test]
    fn remove_project_removes_usage_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let pd = tmp.path().join("proj");
        std::fs::create_dir_all(&pd).unwrap();
        let canonical = std::fs::canonicalize(&pd).unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        add_registered(
            "first",
            canonical.clone(),
            canonical.to_string_lossy().to_string(),
            &data_dir,
        )
        .unwrap();
        let other_dir = tmp.path().join("other");
        std::fs::create_dir_all(&other_dir).unwrap();
        let canon_other = std::fs::canonicalize(&other_dir).unwrap();
        add_registered(
            "second",
            canon_other.clone(),
            canon_other.to_string_lossy().to_string(),
            &data_dir,
        )
        .unwrap();

        let usage_dir = data_dir.join("usage").join("first").join("proxy");
        std::fs::create_dir_all(&usage_dir).unwrap();
        std::fs::write(usage_dir.join("usage.jsonl"), b"{}").unwrap();
        std::fs::write(usage_dir.join("cost-cache.jsonl"), b"{}").unwrap();

        remove_project_with_data_dir("first", &data_dir).unwrap();

        assert!(
            !data_dir.join("usage").join("first").exists(),
            "usage/first must be removed on project removal"
        );
    }

    #[test]
    fn remove_project_removes_only_its_own_ide_lock_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        add_two(tmp.path(), &data_dir);
        let [first, second] = ["first", "second"].map(|project| {
            let lock_dir = compose::prepare_ide_lock_dir(&data_dir, project).unwrap();
            std::fs::write(lock_dir.join("4711.lock"), b"{}").unwrap();
            lock_dir
        });

        remove_project_with_data_dir("first", &data_dir).unwrap();

        assert!(!first.exists());
        assert!(second.join("4711.lock").exists());
    }

    #[test]
    fn the_registered_names_are_the_names_of_the_machine_projects() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        add_two(tmp.path(), &data_dir);

        assert_eq!(
            registered_names_in(&data_dir).unwrap(),
            vec!["first".to_string(), "second".to_string()]
        );
    }

    #[test]
    fn check_registered_accepts_every_registered_project_and_rejects_unknown_names() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        add_two(tmp.path(), &data_dir);

        check_registered_in("first", &data_dir).unwrap();
        check_registered_in("second", &data_dir).unwrap();
        let unknown = check_registered_in("ghost", &data_dir)
            .unwrap_err()
            .to_string();
        assert!(unknown.contains("not found"), "{unknown}");
        assert!(check_registered_in("../escape", &data_dir).is_err());
        assert_eq!(registry(&data_dir).projects.len(), 2);
    }

    #[test]
    fn remove_project_rejects_invalid_name() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let result = remove_project_with_data_dir("../escape", &data_dir);
        assert!(result.is_err());
    }

    #[test]
    fn remove_project_missing_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let pd = tmp.path().join("real");
        std::fs::create_dir_all(&pd).unwrap();
        let canonical = std::fs::canonicalize(&pd).unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        add_registered(
            "real",
            canonical.clone(),
            canonical.to_string_lossy().to_string(),
            &data_dir,
        )
        .unwrap();

        let result = remove_project_with_data_dir("ghost", &data_dir);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("not found"),
            "expected 'not found', got: {err}"
        );
        assert!(registry(&data_dir).find_project("real").is_some());
    }

    #[test]
    fn add_project_sets_the_default_project_only_when_there_is_none() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");

        add_two(tmp.path(), &data_dir);

        let machine = registry(&data_dir);
        assert_eq!(machine.projects.len(), 2);
        assert_eq!(machine.default_project.as_deref(), Some("first"));
    }

    #[test]
    fn add_project_fills_an_empty_default_project_when_projects_are_already_registered() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        register(&data_dir, None, &[("existing", "/work/existing")]);
        let dir = tmp.path().join("fresh");
        std::fs::create_dir_all(&dir).unwrap();
        let canonical = std::fs::canonicalize(&dir).unwrap();

        add_registered(
            "fresh",
            canonical.clone(),
            canonical.to_string_lossy().to_string(),
            &data_dir,
        )
        .unwrap();

        assert_eq!(
            registry(&data_dir).default_project.as_deref(),
            Some("fresh")
        );
    }

    fn register(data_dir: &Path, default: Option<&str>, projects: &[(&str, &str)]) {
        std::fs::create_dir_all(data_dir).unwrap();
        update_machine_in(data_dir, |machine| {
            machine.projects = projects
                .iter()
                .map(|(name, dir)| RegisteredProject {
                    name: name.to_string(),
                    dir: dir.to_string(),
                })
                .collect();
            machine.default_project = default.map(str::to_string);
        })
        .unwrap();
    }

    #[test]
    fn remove_project_keeps_the_default_project_when_another_project_goes() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        add_two(tmp.path(), &data_dir);

        remove_project_with_data_dir("second", &data_dir).unwrap();

        let machine = registry(&data_dir);
        assert!(machine.find_project("second").is_none());
        assert_eq!(machine.default_project.as_deref(), Some("first"));
        assert!(data_dir.join("compose").join("first").exists());
    }

    #[test]
    fn removing_the_default_project_hands_the_default_to_the_first_remaining_project() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        add_two(tmp.path(), &data_dir);
        let third = tmp.path().join("third");
        std::fs::create_dir_all(&third).unwrap();
        let canonical = std::fs::canonicalize(&third).unwrap();
        add_registered(
            "third",
            canonical.clone(),
            canonical.to_string_lossy().to_string(),
            &data_dir,
        )
        .unwrap();

        remove_project_with_data_dir("first", &data_dir).unwrap();

        assert_eq!(
            registry(&data_dir).default_project.as_deref(),
            Some("second")
        );
    }

    #[test]
    fn removing_the_last_project_clears_the_default_project() {
        let tmp = tempfile::tempdir().unwrap();
        let pd = tmp.path().join("proj");
        std::fs::create_dir_all(&pd).unwrap();
        let canonical = std::fs::canonicalize(&pd).unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        add_registered(
            "only",
            canonical.clone(),
            canonical.to_string_lossy().to_string(),
            &data_dir,
        )
        .unwrap();

        remove_project_with_data_dir("only", &data_dir).unwrap();

        let machine = registry(&data_dir);
        assert!(machine.projects.is_empty());
        assert_eq!(machine.default_project, None);
    }

    #[test]
    fn set_default_project_stores_a_registered_project() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        add_two(tmp.path(), &data_dir);

        set_default_project_in("second", &data_dir).unwrap();

        assert_eq!(
            registry(&data_dir).default_project.as_deref(),
            Some("second")
        );
    }

    #[test]
    fn set_default_project_rejects_an_unknown_project_and_keeps_the_default() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        add_two(tmp.path(), &data_dir);

        let error = set_default_project_in("nope", &data_dir)
            .unwrap_err()
            .to_string();

        assert_eq!(error, "Project 'nope' not found");
        assert_eq!(
            registry(&data_dir).default_project.as_deref(),
            Some("first")
        );
    }

    const ORDER_ERROR: &str = "project order must list every registered project exactly once";

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| n.to_string()).collect()
    }

    fn three_projects(data_dir: &Path) {
        register(
            data_dir,
            Some("beta"),
            &[
                ("alpha", "/work/alpha"),
                ("beta", "/work/beta"),
                ("gamma", "/work/gamma"),
            ],
        );
    }

    #[test]
    fn reorder_projects_stores_the_given_order_and_keeps_dirs_and_default() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        three_projects(&data_dir);

        reorder_projects_in(&names(&["gamma", "alpha", "beta"]), &data_dir).unwrap();

        let machine = registry(&data_dir);
        let stored: Vec<(&str, &str)> = machine
            .projects
            .iter()
            .map(|p| (p.name.as_str(), p.dir.as_str()))
            .collect();
        assert_eq!(
            stored,
            vec![
                ("gamma", "/work/gamma"),
                ("alpha", "/work/alpha"),
                ("beta", "/work/beta")
            ]
        );
        assert_eq!(machine.default_project.as_deref(), Some("beta"));
    }

    #[test]
    fn reorder_projects_rejects_a_list_that_misses_a_project() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        three_projects(&data_dir);
        let before = registry(&data_dir).projects;

        let error = reorder_projects_in(&names(&["gamma", "alpha"]), &data_dir)
            .unwrap_err()
            .to_string();

        assert_eq!(error, ORDER_ERROR);
        assert_eq!(registry(&data_dir).projects, before);
    }

    #[test]
    fn reorder_projects_rejects_a_duplicate_name() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        three_projects(&data_dir);
        let before = registry(&data_dir).projects;

        let error = reorder_projects_in(&names(&["gamma", "gamma", "alpha"]), &data_dir)
            .unwrap_err()
            .to_string();

        assert_eq!(error, ORDER_ERROR);
        assert_eq!(registry(&data_dir).projects, before);
    }

    #[test]
    fn reorder_projects_rejects_an_unregistered_name() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        three_projects(&data_dir);
        let before = registry(&data_dir).projects;

        let error = reorder_projects_in(&names(&["gamma", "alpha", "other"]), &data_dir)
            .unwrap_err()
            .to_string();

        assert_eq!(error, ORDER_ERROR);
        assert_eq!(registry(&data_dir).projects, before);
    }

    fn add_two(tmp: &Path, data_dir: &Path) {
        std::fs::create_dir_all(data_dir).unwrap();
        for name in ["first", "second"] {
            let dir = tmp.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let canonical = std::fs::canonicalize(&dir).unwrap();
            add_registered(
                name,
                canonical.clone(),
                canonical.to_string_lossy().to_string(),
                data_dir,
            )
            .unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn remove_project_registry_write_failure_keeps_entry_and_dirs() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let pd = tmp.path().join("proj");
        std::fs::create_dir_all(&pd).unwrap();
        let canonical = std::fs::canonicalize(&pd).unwrap();
        let other_dir = tmp.path().join("other");
        std::fs::create_dir_all(&other_dir).unwrap();
        let canon_other = std::fs::canonicalize(&other_dir).unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        add_registered(
            "victim",
            canonical.clone(),
            canonical.to_string_lossy().to_string(),
            &data_dir,
        )
        .unwrap();
        add_registered(
            "keeper",
            canon_other.clone(),
            canon_other.to_string_lossy().to_string(),
            &data_dir,
        )
        .unwrap();

        let tokens_dir = data_dir.join("tokens").join("victim");
        std::fs::create_dir_all(&tokens_dir).unwrap();
        std::fs::write(tokens_dir.join("secret"), b"tok").unwrap();

        let mut perms = std::fs::metadata(&data_dir).unwrap().permissions();
        perms.set_mode(0o500);
        std::fs::set_permissions(&data_dir, perms).unwrap();

        let result = remove_project_with_data_dir("victim", &data_dir);

        let mut restore = std::fs::metadata(&data_dir).unwrap().permissions();
        restore.set_mode(0o700);
        std::fs::set_permissions(&data_dir, restore).unwrap();

        assert!(
            result.is_err(),
            "should fail because the registry write is blocked"
        );
        assert!(
            tokens_dir.exists(),
            "dirs must stay while the project is still registered"
        );
        assert!(registry(&data_dir).find_project("victim").is_some());
    }

    #[test]
    fn duplicate_unc_path_detected_via_exact_string() {
        let tmp = tempfile::tempdir().unwrap();
        let project_dir = tmp.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();
        let canonical = std::fs::canonicalize(&project_dir).unwrap();
        let unc_str = format!(
            r"\\wsl.localhost\{}\projects\foo",
            crate::consts::wsl_distro_name()
        );

        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        if let Err(e) = add_registered("first", canonical.clone(), unc_str.clone(), &data_dir) {
            panic!("first registration must succeed: {e}");
        }

        let result = add_project_with_validated_dir("second", canonical, unc_str, &data_dir);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("already registered"),
            "expected 'already registered' error, got: {err}"
        );
    }
}
