#![expect(
    clippy::unwrap_used,
    reason = "test-support builder/mock: unwrap on locked test fixtures is sound"
)]

use super::{ContainerRuntime, LockedRuntime, VmExecOutput, VmHostFootprint};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

type RemoveImagesCall = (Vec<String>, bool);

/// Shared introspection handles cloned into the mock before wrapping.
#[derive(Clone, Default)]
pub struct MockHandles {
    /// Recorded `compose_up` project args.
    pub up_calls: Arc<Mutex<Vec<String>>>,
    /// Recorded `compose_down` project args.
    pub down_calls: Arc<Mutex<Vec<String>>>,
    /// Recorded `compose_up_recreate` project args.
    pub recreate_calls: Arc<Mutex<Vec<String>>>,
    /// Recorded `compose_up_service` (project, service) args.
    pub up_service_calls: Arc<Mutex<Vec<(String, String)>>>,
    /// Recorded `compose_ps` project args.
    pub ps_calls: Arc<Mutex<Vec<String>>>,
    /// Recorded `compose_logs` project args.
    pub logs_calls: Arc<Mutex<Vec<String>>>,
    /// Recorded `compose_validate` project args.
    pub validate_calls: Arc<Mutex<Vec<String>>>,
    /// Recorded `build_image` calls.
    pub build_calls: Arc<Mutex<Vec<BuildCall>>>,
    /// Recorded container exec calls.
    pub exec_calls: Arc<Mutex<Vec<ExecCall>>>,
    /// Count of `ensure_ready` calls.
    pub ensure_ready_calls: Arc<AtomicUsize>,
    /// Recorded `vm_exec` calls.
    pub vm_exec_calls: Arc<Mutex<Vec<VmExecCall>>>,
    /// Recorded `remove_images` calls (tags, force).
    pub remove_images_calls: Arc<Mutex<Vec<RemoveImagesCall>>>,
    /// Recorded prune calls by kind.
    pub prune_calls: Arc<Mutex<Vec<&'static str>>>,
    /// Count of `restart_container_engine` calls.
    pub restart_engine_calls: Arc<AtomicUsize>,
    /// Count of `stop_vm` calls.
    pub stop_vm_calls: Arc<AtomicUsize>,
    /// Count of `reset_vm` calls.
    pub reset_vm_calls: Arc<AtomicUsize>,
    /// Whether `prepare_build_context` was called.
    pub prepare_build_context_calls: Arc<AtomicBool>,
    /// Recorded `ensure_internal_network` (name, project) args.
    pub ensure_network_calls: Arc<Mutex<Vec<(String, String)>>>,
    /// Recorded `remove_network` name args.
    pub remove_network_calls: Arc<Mutex<Vec<String>>>,
    /// Recorded `network_exists` name args.
    pub network_exists_calls: Arc<Mutex<Vec<String>>>,
    /// Recorded `remove_dead_ip_reservations` candidate network lists.
    pub reservation_sweep_calls: Arc<Mutex<Vec<Vec<String>>>>,
    /// Whether the project lock was held at each `validate`, `up` and `up_service` call.
    pub lock_held_calls: Arc<Mutex<Vec<(&'static str, bool)>>>,
    /// Order in which the compose up variants and the reservation sweep ran.
    pub start_order: Arc<Mutex<Vec<&'static str>>>,
    stop_calls: Arc<Mutex<Vec<String>>>,
    stop_container_calls: Arc<Mutex<Vec<String>>>,
    pub(crate) inspect_calls: Arc<Mutex<Vec<Vec<String>>>>,
    pub(crate) stats_calls: Arc<Mutex<Vec<Vec<String>>>>,
    pub(crate) meminfo_reads: Arc<AtomicUsize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildCall {
    pub(crate) tag: String,
    pub(crate) context_dir: String,
    pub(crate) containerfile: String,
    pub(crate) build_args: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecCall {
    pub container: String,
    pub argv: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmExecCall {
    pub(super) cmd: String,
    pub(super) args: Vec<String>,
    pub stdin: Vec<u8>,
}

impl MockHandles {
    /// Projects passed to `compose_up`.
    pub fn up_projects(&self) -> Vec<String> {
        self.up_calls.lock().unwrap().clone()
    }
    /// Projects passed to `compose_down`.
    pub fn down_projects(&self) -> Vec<String> {
        self.down_calls.lock().unwrap().clone()
    }
    /// Projects passed to `compose_ps`, in call order.
    pub fn ps_projects(&self) -> Vec<String> {
        self.ps_calls.lock().unwrap().clone()
    }
    /// Tags passed to `build_image`.
    pub fn build_tags(&self) -> Vec<String> {
        self.build_calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| c.tag.clone())
            .collect()
    }
    /// Number of `build_image` calls.
    pub fn build_call_count(&self) -> usize {
        self.build_calls.lock().unwrap().len()
    }
    /// `true` if `tag` was built.
    pub fn was_built(&self, tag: &str) -> bool {
        self.build_calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.tag == tag)
    }
    /// Number of `ensure_ready` calls.
    pub fn ensure_ready_count(&self) -> usize {
        self.ensure_ready_calls.load(Ordering::SeqCst)
    }
    /// `true` if any project was recreated.
    pub fn was_recreated(&self) -> bool {
        !self.recreate_calls.lock().unwrap().is_empty()
    }
    /// Number of `reset_vm` calls.
    pub fn reset_vm_count(&self) -> usize {
        self.reset_vm_calls.load(Ordering::SeqCst)
    }
    /// Network names passed to `ensure_internal_network`, in call order.
    pub fn ensured_networks(&self) -> Vec<String> {
        self.ensure_network_calls
            .lock()
            .unwrap()
            .iter()
            .map(|(name, _)| name.clone())
            .collect()
    }
    /// Network names passed to `remove_network`, in call order.
    pub fn removed_networks(&self) -> Vec<String> {
        self.remove_network_calls.lock().unwrap().clone()
    }
    /// Network names passed to `network_exists`, in call order.
    pub fn probed_networks(&self) -> Vec<String> {
        self.network_exists_calls.lock().unwrap().clone()
    }
    /// Candidate networks of every reservation sweep, in call order.
    pub fn reservation_sweeps(&self) -> Vec<Vec<String>> {
        self.reservation_sweep_calls.lock().unwrap().clone()
    }
    /// Whether the project lock was held at every recorded engine call.
    pub fn lock_held_at_every_call(&self) -> bool {
        let calls = self.lock_held_calls.lock().unwrap();
        !calls.is_empty() && calls.iter().all(|(_, held)| *held)
    }
    #[cfg(test)]
    pub(crate) fn stopped_projects(&self) -> Vec<String> {
        self.stop_calls.lock().unwrap().clone()
    }
    #[cfg(test)]
    pub(crate) fn stopped_containers(&self) -> Vec<String> {
        self.stop_container_calls.lock().unwrap().clone()
    }
    /// `build`, `down`, `validate`, `sweep`, `up`, `recreate` and `up_service` in the order they ran.
    #[cfg(test)]
    pub(crate) fn start_events(&self) -> Vec<&'static str> {
        self.start_order.lock().unwrap().clone()
    }
}

/// Builder for a fully-configurable mock runtime.
pub struct MockRuntimeBuilder {
    handles: MockHandles,
    is_available: bool,
    ensure_ready_result: ResultCell,
    ensure_ready_script: Arc<Mutex<VecDeque<ScriptedEnsureReady>>>,
    fail_on_up: HashSet<String>,
    fail_on_up_service: HashSet<String>,
    fail_on_down: HashSet<String>,
    fail_on_recreate: HashSet<String>,
    ps_responses: HashMap<String, Vec<Value>>,
    ps_error: Option<String>,
    engine_ps_output: String,
    engine_ps_error: Option<String>,
    inspect_error: Option<String>,
    engine_stats_output: String,
    engine_stats_error: Option<String>,
    vm_meminfo: String,
    vm_meminfo_error: Option<String>,
    vm_footprint: VmHostFootprint,
    stop_error: Option<String>,
    logs_response: String,
    logs_error: Option<String>,
    container_logs_response: String,
    image_exists: Arc<Mutex<HashMap<String, bool>>>,
    image_exists_default: bool,
    image_missing_substrings: Vec<String>,
    image_exists_error: Option<String>,
    image_exists_failure_queue: Arc<Mutex<VecDeque<String>>>,
    build_image_result: BuildResult,
    build_attempt_errors: HashMap<(String, u32), String>,
    build_attempts: AttemptCounter,
    build_panic_substrings: Vec<String>,
    container_exec_program: String,
    exec_piped_script: Option<String>,
    exec_piped_hang_secs: Option<u64>,
    exec_piped_hang_used: Arc<Mutex<bool>>,
    exec_piped_orphan_hang_secs: Option<u64>,
    exec_piped_orphan_hang_used: Arc<Mutex<bool>>,
    exec_piped_error: Option<String>,
    exec_piped_failure_queue: Arc<Mutex<Vec<String>>>,
    validate_script: Arc<Mutex<Vec<Result<(), String>>>>,
    validate_default: Result<(), String>,
    vm_exec_responses: HashMap<String, anyhow::Result<VmExecOutput>>,
    vm_exec_as_root_exit: (i32, String),
    vm_exec_as_root_stdout: String,
    reset_vm_result: Result<(), String>,
    stop_vm_result: Result<(), String>,
    restart_engine_result: Result<(), String>,
    buildkit_prune_result: Result<(), String>,
    remove_images_result: Result<(), String>,
    prepare_build_context_root: Option<std::path::PathBuf>,
    engine_teardown_check: fn() -> bool,
    ensure_network_error: Option<String>,
    remove_network_error: Option<String>,
    existing_networks: HashSet<String>,
    network_exists_error: Option<String>,
    reservation_sweep_error: Option<String>,
    data_dir: Option<std::path::PathBuf>,
}

#[derive(Clone)]
enum ResultCell {
    Ok,
    Err(String),
}

enum ScriptedEnsureReady {
    StatusUnreadable(String),
    VmNotFound(String),
    Fails(String),
    DuringTeardown,
}

#[derive(Clone)]
enum BuildResult {
    Ok,
    ErrPerTag(HashMap<String, String>),
    AllErr(String),
}

type AttemptCounter = Arc<Mutex<HashMap<String, u32>>>;

impl Default for MockRuntimeBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl MockRuntimeBuilder {
    /// Creates a builder with default (success) behaviour.
    pub fn new() -> Self {
        Self {
            handles: MockHandles::default(),
            is_available: true,
            ensure_ready_result: ResultCell::Ok,
            ensure_ready_script: Arc::new(Mutex::new(VecDeque::new())),
            fail_on_up: HashSet::new(),
            fail_on_up_service: HashSet::new(),
            fail_on_down: HashSet::new(),
            fail_on_recreate: HashSet::new(),
            ps_responses: HashMap::new(),
            ps_error: None,
            engine_ps_output: String::new(),
            engine_ps_error: None,
            inspect_error: None,
            engine_stats_output: String::new(),
            engine_stats_error: None,
            vm_meminfo: "MemTotal: 16777216 kB\nMemAvailable: 8388608 kB\n".to_string(),
            vm_meminfo_error: None,
            vm_footprint: VmHostFootprint::default(),
            stop_error: None,
            logs_response: String::new(),
            logs_error: None,
            container_logs_response: String::new(),
            image_exists: Arc::new(Mutex::new(HashMap::new())),
            image_exists_default: false,
            image_missing_substrings: Vec::new(),
            image_exists_error: None,
            image_exists_failure_queue: Arc::new(Mutex::new(VecDeque::new())),
            build_image_result: BuildResult::Ok,
            build_attempt_errors: HashMap::new(),
            build_attempts: Arc::new(Mutex::new(HashMap::new())),
            build_panic_substrings: Vec::new(),
            container_exec_program: "true".to_string(),
            exec_piped_script: None,
            exec_piped_hang_secs: None,
            exec_piped_hang_used: Arc::new(Mutex::new(false)),
            exec_piped_orphan_hang_secs: None,
            exec_piped_orphan_hang_used: Arc::new(Mutex::new(false)),
            exec_piped_error: None,
            exec_piped_failure_queue: Arc::new(Mutex::new(Vec::new())),
            validate_script: Arc::new(Mutex::new(Vec::new())),
            validate_default: Ok(()),
            vm_exec_responses: HashMap::new(),
            vm_exec_as_root_exit: (0, String::new()),
            vm_exec_as_root_stdout: String::new(),
            reset_vm_result: Ok(()),
            stop_vm_result: Ok(()),
            restart_engine_result: Ok(()),
            buildkit_prune_result: Ok(()),
            remove_images_result: Ok(()),
            prepare_build_context_root: None,
            engine_teardown_check: || false,
            ensure_network_error: None,
            remove_network_error: None,
            existing_networks: HashSet::new(),
            network_exists_error: None,
            reservation_sweep_error: None,
            data_dir: None,
        }
    }

    /// Clones the introspection handles for later assertions.
    pub fn handles(&self) -> MockHandles {
        self.handles.clone()
    }

    /// Makes `ensure_ready` fail with `msg`.
    pub fn with_ensure_ready_error(mut self, msg: &str) -> Self {
        self.ensure_ready_result = ResultCell::Err(msg.to_string());
        self
    }
    /// Push a scripted `ensure_ready` failure carrying `VmStatusUnreadable`; scripted failures
    /// run first in FIFO order, then the configured result resumes.
    pub fn push_ensure_ready_status_unreadable(self, msg: &str) -> Self {
        self.push_ensure_ready(ScriptedEnsureReady::StatusUnreadable(msg.to_string()))
    }
    /// Makes the runtime ask `started` whether the engine teardown began, as
    /// [`super::engine_teardown_started`] does in production.
    pub fn with_engine_teardown_check(mut self, started: fn() -> bool) -> Self {
        self.engine_teardown_check = started;
        self
    }
    /// Push a scripted `ensure_ready` failure carrying `VmNotFound`.
    pub fn push_ensure_ready_vm_not_found(self, msg: &str) -> Self {
        self.push_ensure_ready(ScriptedEnsureReady::VmNotFound(msg.to_string()))
    }
    /// Push a scripted plain `ensure_ready` failure with `msg`.
    pub fn push_ensure_ready_failure(self, msg: &str) -> Self {
        self.push_ensure_ready(ScriptedEnsureReady::Fails(msg.to_string()))
    }
    /// Push a scripted `ensure_ready` failure carrying `EngineTearingDown`.
    pub fn push_ensure_ready_during_teardown(self) -> Self {
        self.push_ensure_ready(ScriptedEnsureReady::DuringTeardown)
    }
    fn push_ensure_ready(self, outcome: ScriptedEnsureReady) -> Self {
        self.ensure_ready_script.lock().unwrap().push_back(outcome);
        self
    }
    /// Sets the value returned by `is_available`.
    pub fn with_is_available(mut self, available: bool) -> Self {
        self.is_available = available;
        self
    }
    /// Makes `compose_up` fail for these projects.
    pub fn with_fail_on_up(mut self, projects: &[&str]) -> Self {
        self.fail_on_up = projects.iter().map(|s| s.to_string()).collect();
        self
    }
    /// Makes `compose_up_service` fail for these service names.
    pub fn with_fail_on_up_service(mut self, services: &[&str]) -> Self {
        self.fail_on_up_service = services.iter().map(|s| s.to_string()).collect();
        self
    }
    /// Makes `compose_down` fail for these projects.
    pub fn with_fail_on_down(mut self, projects: &[&str]) -> Self {
        self.fail_on_down = projects.iter().map(|s| s.to_string()).collect();
        self
    }
    /// Makes `compose_up_recreate` fail for these projects.
    pub fn with_fail_on_recreate(mut self, projects: &[&str]) -> Self {
        self.fail_on_recreate = projects.iter().map(|s| s.to_string()).collect();
        self
    }
    /// Sets the `compose_ps` response for `project` (default: empty).
    pub fn with_ps_response(mut self, project: &str, containers: Vec<Value>) -> Self {
        self.ps_responses.insert(project.to_string(), containers);
        self
    }
    /// Makes every `compose_ps` call fail with `msg`.
    pub fn with_ps_error(mut self, msg: &str) -> Self {
        self.ps_error = Some(msg.to_string());
        self
    }
    /// Adds a project container.
    pub fn with_stack_container(mut self, project: &str, service: &str, status: &str) -> Self {
        let row = crate::stacks::test_support::ps_row_json(
            &format!("{project}-{service}"),
            project,
            service,
            "false",
            status,
            "2026-12-27T10:00:00Z",
        );
        self.engine_ps_output.push_str(&row);
        self.engine_ps_output.push('\n');
        self
    }
    /// Fails the all-projects listing.
    pub fn with_engine_ps_error(mut self, msg: &str) -> Self {
        self.engine_ps_error = Some(msg.to_string());
        self
    }
    #[cfg(test)]
    pub(crate) fn with_inspect_error(mut self, msg: &str) -> Self {
        self.inspect_error = Some(msg.to_string());
        self
    }
    #[cfg(test)]
    pub(crate) fn with_container_memory(
        mut self,
        project: &str,
        service: &str,
        mem_usage: &str,
    ) -> Self {
        let row = serde_json::json!({
            "Name": format!("speedwave_{project}_{service}"),
            "ID": format!("{project}-{service}"),
            "MemUsage": mem_usage,
        });
        self.engine_stats_output.push_str(&row.to_string());
        self.engine_stats_output.push('\n');
        self
    }
    #[cfg(test)]
    pub(crate) fn with_engine_stats_output(mut self, output: &str) -> Self {
        self.engine_stats_output = output.to_string();
        self
    }
    #[cfg(test)]
    pub(crate) fn with_engine_stats_error(mut self, msg: &str) -> Self {
        self.engine_stats_error = Some(msg.to_string());
        self
    }
    #[cfg(test)]
    pub(crate) fn with_vm_meminfo(mut self, text: &str) -> Self {
        self.vm_meminfo = text.to_string();
        self
    }
    #[cfg(test)]
    pub(crate) fn with_vm_meminfo_error(mut self, msg: &str) -> Self {
        self.vm_meminfo_error = Some(msg.to_string());
        self
    }
    #[cfg(test)]
    pub(crate) fn with_vm_footprint(
        mut self,
        allocated: Option<u64>,
        resident: Option<u64>,
    ) -> Self {
        self.vm_footprint = VmHostFootprint {
            allocated,
            resident,
        };
        self
    }
    #[cfg(test)]
    pub(crate) fn with_stop_error(mut self, msg: &str) -> Self {
        self.stop_error = Some(msg.to_string());
        self
    }
    /// Sets the exact `image_exists` result for `tag`.
    pub fn with_image_exists(self, tag: &str, exists: bool) -> Self {
        self.image_exists
            .lock()
            .unwrap()
            .insert(tag.to_string(), exists);
        self
    }
    /// Makes `image_exists` fail with `msg`.
    pub fn with_image_exists_error(mut self, msg: &str) -> Self {
        self.image_exists_error = Some(msg.to_string());
        self
    }
    /// Push a scripted `image_exists` failure (FIFO); the normal answer resumes once the queue is empty.
    pub fn push_image_exists_failure(self, msg: &str) -> Self {
        self.image_exists_failure_queue
            .lock()
            .unwrap()
            .push_back(msg.to_string());
        self
    }
    /// Default for `image_exists(tag)` when no exact-match override is set and no
    /// `image_missing_substring` matches the tag. Default: `false`.
    pub fn with_image_exists_default(mut self, default: bool) -> Self {
        self.image_exists_default = default;
        self
    }
    /// Make `image_exists(tag)` return `false` whenever `tag` contains `substring`. Wins over
    /// `image_exists_default` but loses to an exact override set via `with_image_exists`.
    pub fn with_image_missing_substring(mut self, substring: &str) -> Self {
        self.image_missing_substrings.push(substring.to_string());
        self
    }
    /// Makes `build_image(tag)` fail with `msg`.
    pub fn with_build_error_for(mut self, tag: &str, msg: &str) -> Self {
        let map = match self.build_image_result {
            BuildResult::ErrPerTag(m) => m,
            _ => HashMap::new(),
        };
        let mut new_map = map;
        new_map.insert(tag.to_string(), msg.to_string());
        self.build_image_result = BuildResult::ErrPerTag(new_map);
        self
    }
    /// Makes every `build_image` fail with `msg`.
    pub fn with_all_builds_failing(mut self, msg: &str) -> Self {
        self.build_image_result = BuildResult::AllErr(msg.to_string());
        self
    }
    /// Fail `build_image(tag)` only on the given 1-based attempt count. Attempts are tracked
    /// per-tag — calling `build_image("a:1")` three times surfaces attempts 1, 2, 3.
    pub fn with_build_error_for_attempt(mut self, tag: &str, attempt: u32, msg: &str) -> Self {
        self.build_attempt_errors
            .insert((tag.to_string(), attempt), msg.to_string());
        self
    }
    /// Make `build_image` panic whenever the tag contains any of the given
    /// substrings. Used by tests that verify worker-thread panic propagation.
    pub fn with_build_panic_for(mut self, tag_substring: &str) -> Self {
        self.build_panic_substrings.push(tag_substring.to_string());
        self
    }
    /// Make `prune_buildkit_cache` return an error with the given message.
    pub fn with_prune_buildkit_error(mut self, msg: &str) -> Self {
        self.buildkit_prune_result = Err(msg.to_string());
        self
    }
    /// Make `remove_images` return an error with the given message.
    /// The call is still recorded in `handles.remove_images_calls` before failing.
    pub fn with_remove_images_error(mut self, msg: &str) -> Self {
        self.remove_images_result = Err(msg.to_string());
        self
    }
    /// Make `container_exec_piped` return a `Command` whose stdout is `script`.
    /// Used by tests that drive a real reader over the returned `Command`'s output.
    pub fn with_exec_piped_script(mut self, script: &str) -> Self {
        self.exec_piped_script = Some(script.to_string());
        self
    }
    /// ONE-SHOT hang: the first `container_exec_piped` call returns a real
    /// `sh -c "sleep <secs>"` child (alive, zero stdout); later calls fall through.
    pub fn with_exec_piped_hang(mut self, sleep_secs: u64) -> Self {
        self.exec_piped_hang_secs = Some(sleep_secs);
        self
    }
    /// ONE-SHOT orphan hang: the first `container_exec_piped` call returns a
    /// `sh -c "sleep <secs> & exit 0"` child. The shell exits immediately
    /// (`child.wait()` returns) but the orphaned `sleep` inherits and holds
    /// the stdout pipe write end open, so a reader blocked on it never sees
    /// EOF. Later calls fall through.
    pub fn with_exec_piped_orphan_hang(mut self, sleep_secs: u64) -> Self {
        self.exec_piped_orphan_hang_secs = Some(sleep_secs);
        self
    }
    /// Makes `container_exec_piped` fail with `msg`.
    pub fn with_exec_piped_error(mut self, msg: &str) -> Self {
        self.exec_piped_error = Some(msg.to_string());
        self
    }
    /// Push a scripted failing result for `container_exec_piped` (FIFO): writes `stderr_msg`
    /// to stderr and exits non-zero; falls back to default success once the queue is empty.
    pub fn push_exec_piped_failure(self, stderr_msg: &str) -> Self {
        self.exec_piped_failure_queue
            .lock()
            .unwrap()
            .push(stderr_msg.to_string());
        self
    }
    /// Push a `Result` to the compose_validate scripted queue. First call pops first item.
    pub fn push_validate_result(self, result: Result<(), String>) -> Self {
        self.validate_script.lock().unwrap().push(result);
        self
    }
    /// Makes `reset_vm` fail with `msg`.
    pub fn with_reset_vm_error(mut self, msg: &str) -> Self {
        self.reset_vm_result = Err(msg.to_string());
        self
    }
    /// Makes `stop_vm` fail with `msg`.
    pub fn with_stop_vm_error(mut self, msg: &str) -> Self {
        self.stop_vm_result = Err(msg.to_string());
        self
    }
    /// Makes every `vm_exec_as_root` call exit with `code` and print `stderr` (the call is still
    /// recorded in `vm_exec_calls`); the default is exit code 0 with empty output.
    pub fn with_vm_exec_as_root_exit(mut self, code: i32, stderr: &str) -> Self {
        self.vm_exec_as_root_exit = (code, stderr.to_string());
        self
    }
    /// Makes every `vm_exec_as_root` call print `stdout`.
    pub fn with_vm_exec_as_root_stdout(mut self, stdout: &str) -> Self {
        self.vm_exec_as_root_stdout = stdout.to_string();
        self
    }
    /// Makes the runtime read project compose files under `data_dir` instead of the empty
    /// temporary data dir the mock owns by default.
    pub fn with_data_dir(mut self, data_dir: &std::path::Path) -> Self {
        self.data_dir = Some(data_dir.to_path_buf());
        self
    }
    /// Makes every `ensure_internal_network` fail with `msg` (the call is still recorded).
    pub fn with_ensure_network_error(mut self, msg: &str) -> Self {
        self.ensure_network_error = Some(msg.to_string());
        self
    }
    /// Makes every `remove_network` fail with `msg` (the call is still recorded).
    pub fn with_remove_network_error(mut self, msg: &str) -> Self {
        self.remove_network_error = Some(msg.to_string());
        self
    }
    /// Makes `network_exists` report `name` present until `remove_network` removes it.
    pub fn with_existing_network(mut self, name: &str) -> Self {
        self.existing_networks.insert(name.to_string());
        self
    }
    /// Makes every `network_exists` fail with `msg` (the call is still recorded).
    pub fn with_network_exists_error(mut self, msg: &str) -> Self {
        self.network_exists_error = Some(msg.to_string());
        self
    }
    /// Makes every `remove_dead_ip_reservations` fail with `msg` (the call is still recorded).
    pub fn with_reservation_sweep_error(mut self, msg: &str) -> Self {
        self.reservation_sweep_error = Some(msg.to_string());
        self
    }
    /// Sets the path `prepare_build_context` returns.
    pub fn with_prepare_build_context_root(mut self, root: std::path::PathBuf) -> Self {
        self.prepare_build_context_root = Some(root);
        self
    }

    /// Builds the mock and wraps it in `LockedRuntime`. Returns both — keep
    /// `handles` to inspect state after the runtime is consumed.
    pub fn build(self) -> (LockedRuntime, MockHandles) {
        let handles = self.handles.clone();
        let owned_data_dir = self.data_dir.is_none().then(|| {
            tempfile::tempdir()
                .unwrap_or_else(|e| panic!("mock runtime could not create its data dir: {e}"))
        });
        let data_dir = self
            .data_dir
            .or_else(|| owned_data_dir.as_ref().map(|d| d.path().to_path_buf()));
        let mock = MockRuntime {
            _owned_data_dir: owned_data_dir,
            handles: self.handles,
            is_available: self.is_available,
            ensure_ready_result: self.ensure_ready_result,
            ensure_ready_script: self.ensure_ready_script,
            fail_on_up: self.fail_on_up,
            fail_on_up_service: self.fail_on_up_service,
            fail_on_down: self.fail_on_down,
            fail_on_recreate: self.fail_on_recreate,
            ps_responses: self.ps_responses,
            ps_error: self.ps_error,
            engine_ps_output: self.engine_ps_output,
            engine_ps_error: self.engine_ps_error,
            inspect_error: self.inspect_error,
            engine_stats_output: self.engine_stats_output,
            engine_stats_error: self.engine_stats_error,
            vm_meminfo: self.vm_meminfo,
            vm_meminfo_error: self.vm_meminfo_error,
            vm_footprint: self.vm_footprint,
            stop_error: self.stop_error,
            logs_response: self.logs_response,
            logs_error: self.logs_error,
            container_logs_response: self.container_logs_response,
            image_exists: self.image_exists,
            image_exists_default: self.image_exists_default,
            image_missing_substrings: self.image_missing_substrings,
            image_exists_error: self.image_exists_error,
            image_exists_failure_queue: self.image_exists_failure_queue,
            build_image_result: self.build_image_result,
            build_attempt_errors: self.build_attempt_errors,
            build_attempts: self.build_attempts,
            build_panic_substrings: self.build_panic_substrings,
            container_exec_program: self.container_exec_program,
            exec_piped_script: self.exec_piped_script,
            exec_piped_hang_secs: self.exec_piped_hang_secs,
            exec_piped_hang_used: self.exec_piped_hang_used,
            exec_piped_orphan_hang_secs: self.exec_piped_orphan_hang_secs,
            exec_piped_orphan_hang_used: self.exec_piped_orphan_hang_used,
            exec_piped_error: self.exec_piped_error,
            exec_piped_failure_queue: self.exec_piped_failure_queue,
            validate_script: self.validate_script,
            validate_default: self.validate_default,
            vm_exec_responses: self.vm_exec_responses,
            vm_exec_as_root_exit: self.vm_exec_as_root_exit,
            vm_exec_as_root_stdout: self.vm_exec_as_root_stdout,
            reset_vm_result: self.reset_vm_result,
            stop_vm_result: self.stop_vm_result,
            restart_engine_result: self.restart_engine_result,
            buildkit_prune_result: self.buildkit_prune_result,
            remove_images_result: self.remove_images_result,
            prepare_build_context_root: self.prepare_build_context_root,
            ensure_network_error: self.ensure_network_error,
            remove_network_error: self.remove_network_error,
            existing_networks: Mutex::new(self.existing_networks),
            network_exists_error: self.network_exists_error,
            reservation_sweep_error: self.reservation_sweep_error,
        };
        (
            LockedRuntime::new(Box::new(mock), self.engine_teardown_check)
                .with_data_dir_override(data_dir),
            handles,
        )
    }
}

struct MockRuntime {
    _owned_data_dir: Option<tempfile::TempDir>,
    handles: MockHandles,
    is_available: bool,
    ensure_ready_result: ResultCell,
    ensure_ready_script: Arc<Mutex<VecDeque<ScriptedEnsureReady>>>,
    fail_on_up: HashSet<String>,
    fail_on_up_service: HashSet<String>,
    fail_on_down: HashSet<String>,
    fail_on_recreate: HashSet<String>,
    ps_responses: HashMap<String, Vec<Value>>,
    ps_error: Option<String>,
    engine_ps_output: String,
    engine_ps_error: Option<String>,
    inspect_error: Option<String>,
    engine_stats_output: String,
    engine_stats_error: Option<String>,
    vm_meminfo: String,
    vm_meminfo_error: Option<String>,
    vm_footprint: VmHostFootprint,
    stop_error: Option<String>,
    logs_response: String,
    logs_error: Option<String>,
    container_logs_response: String,
    image_exists: Arc<Mutex<HashMap<String, bool>>>,
    image_exists_default: bool,
    image_missing_substrings: Vec<String>,
    image_exists_error: Option<String>,
    image_exists_failure_queue: Arc<Mutex<VecDeque<String>>>,
    build_image_result: BuildResult,
    build_attempt_errors: HashMap<(String, u32), String>,
    build_attempts: AttemptCounter,
    build_panic_substrings: Vec<String>,
    container_exec_program: String,
    exec_piped_script: Option<String>,
    exec_piped_hang_secs: Option<u64>,
    exec_piped_hang_used: Arc<Mutex<bool>>,
    exec_piped_orphan_hang_secs: Option<u64>,
    exec_piped_orphan_hang_used: Arc<Mutex<bool>>,
    exec_piped_error: Option<String>,
    exec_piped_failure_queue: Arc<Mutex<Vec<String>>>,
    validate_script: Arc<Mutex<Vec<Result<(), String>>>>,
    validate_default: Result<(), String>,
    vm_exec_responses: HashMap<String, anyhow::Result<VmExecOutput>>,
    vm_exec_as_root_exit: (i32, String),
    vm_exec_as_root_stdout: String,
    reset_vm_result: Result<(), String>,
    stop_vm_result: Result<(), String>,
    restart_engine_result: Result<(), String>,
    buildkit_prune_result: Result<(), String>,
    remove_images_result: Result<(), String>,
    prepare_build_context_root: Option<std::path::PathBuf>,
    ensure_network_error: Option<String>,
    remove_network_error: Option<String>,
    existing_networks: Mutex<HashSet<String>>,
    network_exists_error: Option<String>,
    reservation_sweep_error: Option<String>,
}

impl MockRuntime {
    fn note_lock_held(&self, call: &'static str, project: &str) {
        self.handles
            .lock_held_calls
            .lock()
            .unwrap()
            .push((call, super::locked::project_lock_held(project)));
    }
}

impl ContainerRuntime for MockRuntime {
    fn compose_up(&self, project: &str) -> anyhow::Result<()> {
        self.handles.start_order.lock().unwrap().push("up");
        self.note_lock_held("up", project);
        self.handles
            .up_calls
            .lock()
            .unwrap()
            .push(project.to_string());
        if self.fail_on_up.contains(project) {
            anyhow::bail!("mock compose_up failure for '{project}'");
        }
        Ok(())
    }

    fn compose_down(&self, project: &str) -> anyhow::Result<()> {
        self.handles.start_order.lock().unwrap().push("down");
        self.handles
            .down_calls
            .lock()
            .unwrap()
            .push(project.to_string());
        if self.fail_on_down.contains(project) {
            anyhow::bail!("mock compose_down failure for '{project}'");
        }
        Ok(())
    }

    fn compose_ps(&self, project: &str) -> anyhow::Result<Vec<Value>> {
        self.handles
            .ps_calls
            .lock()
            .unwrap()
            .push(project.to_string());
        if let Some(err) = &self.ps_error {
            anyhow::bail!("{err}");
        }
        Ok(self.ps_responses.get(project).cloned().unwrap_or_default())
    }

    fn engine_ps_all(&self, _label_filter: &str, _format: &str) -> anyhow::Result<String> {
        if let Some(err) = &self.engine_ps_error {
            anyhow::bail!("{err}");
        }
        Ok(self.engine_ps_output.clone())
    }

    fn inspect_containers(&self, ids: &[String]) -> anyhow::Result<String> {
        self.handles
            .inspect_calls
            .lock()
            .unwrap()
            .push(ids.to_vec());
        if let Some(err) = &self.inspect_error {
            anyhow::bail!("{err}");
        }
        Ok(String::new())
    }

    fn engine_stats(&self, ids: &[String]) -> anyhow::Result<String> {
        self.handles.stats_calls.lock().unwrap().push(ids.to_vec());
        if let Some(err) = &self.engine_stats_error {
            anyhow::bail!("{err}");
        }
        let rows: Vec<&str> = self
            .engine_stats_output
            .lines()
            .filter(|line| {
                serde_json::from_str::<serde_json::Value>(line)
                    .ok()
                    .and_then(|row| row["ID"].as_str().map(|id| ids.iter().any(|i| i == id)))
                    .unwrap_or(true)
            })
            .collect();
        Ok(rows.join("\n"))
    }

    fn vm_meminfo(&self) -> anyhow::Result<String> {
        self.handles.meminfo_reads.fetch_add(1, Ordering::SeqCst);
        if let Some(err) = &self.vm_meminfo_error {
            anyhow::bail!("{err}");
        }
        Ok(self.vm_meminfo.clone())
    }

    fn vm_host_footprint(&self) -> anyhow::Result<VmHostFootprint> {
        Ok(self.vm_footprint)
    }

    fn compose_stop(&self, project: &str) -> anyhow::Result<()> {
        self.handles.start_order.lock().unwrap().push("stop");
        self.handles
            .stop_calls
            .lock()
            .unwrap()
            .push(project.to_string());
        if let Some(err) = &self.stop_error {
            anyhow::bail!("{err}");
        }
        Ok(())
    }

    fn stop_container(&self, container: &str) -> anyhow::Result<()> {
        self.handles
            .start_order
            .lock()
            .unwrap()
            .push("stop_container");
        self.handles
            .stop_container_calls
            .lock()
            .unwrap()
            .push(container.to_string());
        if let Some(err) = &self.stop_error {
            anyhow::bail!("{err}");
        }
        Ok(())
    }

    fn container_exec(&self, container: &str, cmd: &[&str]) -> Command {
        self.handles.exec_calls.lock().unwrap().push(ExecCall {
            container: container.to_string(),
            argv: cmd.iter().map(|s| s.to_string()).collect(),
        });
        // SSOT-allow: test fixture spawn
        Command::new(&self.container_exec_program)
    }

    fn container_exec_piped(&self, container: &str, cmd: &[&str]) -> anyhow::Result<Command> {
        self.handles.exec_calls.lock().unwrap().push(ExecCall {
            container: container.to_string(),
            argv: cmd.iter().map(|s| s.to_string()).collect(),
        });
        if let Some(secs) = self.exec_piped_hang_secs {
            let mut used = self.exec_piped_hang_used.lock().unwrap();
            if !*used {
                *used = true;
                // SSOT-allow: test fixture spawn
                let mut c = Command::new("sh");
                c.args(["-c", &format!("sleep {secs}")]);
                return Ok(c);
            }
        }
        if let Some(secs) = self.exec_piped_orphan_hang_secs {
            let mut used = self.exec_piped_orphan_hang_used.lock().unwrap();
            if !*used {
                *used = true;
                // SSOT-allow: test fixture spawn
                let mut c = Command::new("sh");
                c.args(["-c", &format!("sleep {secs} & exit 0")]);
                return Ok(c);
            }
        }
        if let Some(err) = &self.exec_piped_error {
            anyhow::bail!("{err}");
        }
        let next_failure = {
            let mut q = self.exec_piped_failure_queue.lock().unwrap();
            if q.is_empty() {
                None
            } else {
                Some(q.remove(0))
            }
        };
        if let Some(msg) = next_failure {
            // SSOT-allow: test fixture spawn
            let mut c = Command::new("sh");
            c.env("SW_MOCK_EXEC_STDERR", msg)
                .args(["-c", "echo \"$SW_MOCK_EXEC_STDERR\" >&2; exit 1"]);
            return Ok(c);
        }
        if let Some(script) = &self.exec_piped_script {
            // SSOT-allow: test fixture spawn
            let mut c = Command::new("sh");
            c.env("SW_MOCK_EXEC_SCRIPT", script)
                .args(["-c", "printf '%s' \"$SW_MOCK_EXEC_SCRIPT\""]);
            return Ok(c);
        }
        // SSOT-allow: test fixture spawn
        Ok(Command::new(&self.container_exec_program))
    }

    fn is_available(&self) -> bool {
        self.is_available
    }

    fn ensure_ready(&self) -> anyhow::Result<()> {
        self.handles
            .ensure_ready_calls
            .fetch_add(1, Ordering::SeqCst);
        let scripted = self.ensure_ready_script.lock().unwrap().pop_front();
        match scripted {
            Some(ScriptedEnsureReady::StatusUnreadable(msg)) => {
                return Err(super::VmStatusUnreadable::error(msg));
            }
            Some(ScriptedEnsureReady::VmNotFound(msg)) => {
                return Err(super::VmNotFound::error(msg));
            }
            Some(ScriptedEnsureReady::Fails(msg)) => anyhow::bail!("{msg}"),
            Some(ScriptedEnsureReady::DuringTeardown) => {
                return Err(anyhow::Error::new(super::EngineTearingDown));
            }
            None => {}
        }
        match &self.ensure_ready_result {
            ResultCell::Ok => Ok(()),
            ResultCell::Err(e) => anyhow::bail!("{e}"),
        }
    }

    fn build_image(
        &self,
        tag: &str,
        context_dir: &str,
        containerfile: &str,
        build_args: &[(&str, &str)],
    ) -> anyhow::Result<()> {
        self.handles.start_order.lock().unwrap().push("build");
        for needle in &self.build_panic_substrings {
            if tag.contains(needle.as_str()) {
                panic!("mock build_image panic for tag containing {needle:?}");
            }
        }
        self.handles.build_calls.lock().unwrap().push(BuildCall {
            tag: tag.to_string(),
            context_dir: context_dir.to_string(),
            containerfile: containerfile.to_string(),
            build_args: build_args
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        });
        let attempt = {
            let mut counters = self.build_attempts.lock().unwrap();
            let entry = counters.entry(tag.to_string()).or_insert(0);
            *entry += 1;
            *entry
        };
        let outcome = if let Some(msg) = self.build_attempt_errors.get(&(tag.to_string(), attempt))
        {
            Err(msg.clone())
        } else {
            match &self.build_image_result {
                BuildResult::Ok => Ok(()),
                BuildResult::AllErr(msg) => Err(msg.clone()),
                BuildResult::ErrPerTag(map) => match map.get(tag) {
                    Some(msg) => Err(msg.clone()),
                    None => Ok(()),
                },
            }
        };
        match outcome {
            Ok(()) => {
                self.image_exists
                    .lock()
                    .unwrap()
                    .insert(tag.to_string(), true);
                Ok(())
            }
            Err(msg) => anyhow::bail!("{msg}"),
        }
    }

    fn prepare_build_context(
        &self,
        build_root: &std::path::Path,
    ) -> anyhow::Result<std::path::PathBuf> {
        self.handles
            .prepare_build_context_calls
            .store(true, Ordering::SeqCst);
        Ok(self
            .prepare_build_context_root
            .clone()
            .unwrap_or_else(|| build_root.to_path_buf()))
    }

    fn container_logs(&self, container: &str, _tail: u32) -> anyhow::Result<String> {
        self.handles
            .logs_calls
            .lock()
            .unwrap()
            .push(container.to_string());
        Ok(self.container_logs_response.clone())
    }

    fn compose_logs(&self, project: &str, _tail: u32) -> anyhow::Result<String> {
        self.handles
            .logs_calls
            .lock()
            .unwrap()
            .push(project.to_string());
        if let Some(err) = &self.logs_error {
            anyhow::bail!("{err}");
        }
        Ok(self.logs_response.clone())
    }

    fn image_exists(&self, tag: &str) -> anyhow::Result<bool> {
        let next_failure = self.image_exists_failure_queue.lock().unwrap().pop_front();
        if let Some(err) = next_failure {
            anyhow::bail!("{err}");
        }
        if let Some(err) = &self.image_exists_error {
            anyhow::bail!("{err}");
        }
        if let Some(v) = self.image_exists.lock().unwrap().get(tag).copied() {
            return Ok(v);
        }
        if self
            .image_missing_substrings
            .iter()
            .any(|s| tag.contains(s.as_str()))
        {
            return Ok(false);
        }
        Ok(self.image_exists_default)
    }

    fn compose_up_recreate(&self, project: &str) -> anyhow::Result<()> {
        self.handles.start_order.lock().unwrap().push("recreate");
        self.handles
            .recreate_calls
            .lock()
            .unwrap()
            .push(project.to_string());
        if self.fail_on_recreate.contains(project) {
            anyhow::bail!("mock compose_up_recreate failure for '{project}'");
        }
        Ok(())
    }

    fn compose_up_service(&self, project: &str, service: &str) -> anyhow::Result<()> {
        super::validate_service_name(service)?;
        self.handles.start_order.lock().unwrap().push("up_service");
        self.note_lock_held("up_service", project);
        self.handles
            .up_service_calls
            .lock()
            .unwrap()
            .push((project.to_string(), service.to_string()));
        if self.fail_on_up_service.contains(service) {
            anyhow::bail!("mock compose_up_service failure for '{service}'");
        }
        Ok(())
    }

    fn ensure_internal_network(&self, name: &str, project: &str) -> anyhow::Result<()> {
        self.handles
            .ensure_network_calls
            .lock()
            .unwrap()
            .push((name.to_string(), project.to_string()));
        match &self.ensure_network_error {
            Some(msg) => anyhow::bail!("{msg}"),
            None => Ok(()),
        }
    }

    fn remove_network(&self, name: &str) -> anyhow::Result<()> {
        self.handles
            .remove_network_calls
            .lock()
            .unwrap()
            .push(name.to_string());
        match &self.remove_network_error {
            Some(msg) => anyhow::bail!("{msg}"),
            None => {
                self.existing_networks.lock().unwrap().remove(name);
                Ok(())
            }
        }
    }

    fn network_exists(&self, name: &str) -> anyhow::Result<bool> {
        self.handles
            .network_exists_calls
            .lock()
            .unwrap()
            .push(name.to_string());
        match &self.network_exists_error {
            Some(msg) => anyhow::bail!("{msg}"),
            None => Ok(self.existing_networks.lock().unwrap().contains(name)),
        }
    }

    fn remove_dead_ip_reservations(
        &self,
        candidate_networks: &[String],
    ) -> anyhow::Result<Vec<super::ip_reservations::Reservation>> {
        self.handles.start_order.lock().unwrap().push("sweep");
        self.handles
            .reservation_sweep_calls
            .lock()
            .unwrap()
            .push(candidate_networks.to_vec());
        match &self.reservation_sweep_error {
            Some(msg) => anyhow::bail!("{msg}"),
            None => Ok(Vec::new()),
        }
    }

    fn compose_validate(&self, project: &str) -> anyhow::Result<()> {
        self.handles.start_order.lock().unwrap().push("validate");
        self.note_lock_held("validate", project);
        self.handles
            .validate_calls
            .lock()
            .unwrap()
            .push(project.to_string());
        let next = {
            let mut q = self.validate_script.lock().unwrap();
            if q.is_empty() {
                None
            } else {
                Some(q.remove(0))
            }
        };
        match next.unwrap_or_else(|| self.validate_default.clone()) {
            Ok(()) => Ok(()),
            Err(e) => anyhow::bail!("{e}"),
        }
    }

    fn remove_images(&self, tags: &[String], force: bool) -> anyhow::Result<()> {
        self.handles
            .remove_images_calls
            .lock()
            .unwrap()
            .push((tags.to_vec(), force));
        match &self.remove_images_result {
            Ok(()) => Ok(()),
            Err(e) => anyhow::bail!("{e}"),
        }
    }

    fn system_prune(&self) -> anyhow::Result<()> {
        self.handles.prune_calls.lock().unwrap().push("system");
        Ok(())
    }

    fn prune_buildkit_cache(&self) -> anyhow::Result<()> {
        self.handles.prune_calls.lock().unwrap().push("buildkit");
        match &self.buildkit_prune_result {
            Ok(()) => Ok(()),
            Err(e) => anyhow::bail!("{e}"),
        }
    }

    fn prune_unused_images(&self) -> anyhow::Result<()> {
        self.handles.prune_calls.lock().unwrap().push("unused");
        Ok(())
    }

    fn restart_container_engine(&self) -> anyhow::Result<()> {
        self.handles
            .restart_engine_calls
            .fetch_add(1, Ordering::SeqCst);
        match &self.restart_engine_result {
            Ok(()) => Ok(()),
            Err(e) => anyhow::bail!("{e}"),
        }
    }

    fn stop_vm(&self) -> anyhow::Result<()> {
        self.handles.stop_vm_calls.fetch_add(1, Ordering::SeqCst);
        match &self.stop_vm_result {
            Ok(()) => Ok(()),
            Err(e) => anyhow::bail!("{e}"),
        }
    }

    fn reset_vm(&self) -> anyhow::Result<()> {
        self.handles.reset_vm_calls.fetch_add(1, Ordering::SeqCst);
        match &self.reset_vm_result {
            Ok(()) => Ok(()),
            Err(e) => anyhow::bail!("{e}"),
        }
    }

    fn vm_exec(
        &self,
        cmd: &str,
        args: &[&str],
        stdin: &[u8],
        _timeout: std::time::Duration,
    ) -> anyhow::Result<VmExecOutput> {
        self.handles.vm_exec_calls.lock().unwrap().push(VmExecCall {
            cmd: cmd.to_string(),
            args: args.iter().map(|s| s.to_string()).collect(),
            stdin: stdin.to_vec(),
        });
        let key = format!("{} {}", cmd, args.join(" "));
        match self.vm_exec_responses.get(&key) {
            Some(Ok(v)) => Ok(VmExecOutput {
                status: v.status,
                stdout: v.stdout.clone(),
                stderr: v.stderr.clone(),
            }),
            Some(Err(e)) => anyhow::bail!("{e}"),
            None => anyhow::bail!("mock vm_exec: no response configured for '{key}'"),
        }
    }

    fn vm_exec_as_root(
        &self,
        cmd: &str,
        args: &[&str],
        stdin: &[u8],
        _timeout: std::time::Duration,
    ) -> anyhow::Result<VmExecOutput> {
        self.handles.vm_exec_calls.lock().unwrap().push(VmExecCall {
            cmd: cmd.to_string(),
            args: args.iter().map(|s| s.to_string()).collect(),
            stdin: stdin.to_vec(),
        });
        let (code, stderr) = &self.vm_exec_as_root_exit;
        Ok(VmExecOutput {
            status: exit_status(*code),
            stdout: self.vm_exec_as_root_stdout.clone().into_bytes(),
            stderr: stderr.clone().into_bytes(),
        })
    }
}

#[cfg(unix)]
fn exit_status(code: i32) -> std::process::ExitStatus {
    std::os::unix::process::ExitStatusExt::from_raw(code << 8)
}

#[cfg(windows)]
fn exit_status(code: i32) -> std::process::ExitStatus {
    std::os::windows::process::ExitStatusExt::from_raw(code as u32)
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
mod tests {
    use super::*;

    #[test]
    fn default_builder_returns_passthrough_runtime() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        assert!(rt.is_available());
        assert!(rt.ensure_ready().is_ok());
        assert!(rt.compose_up("p").is_ok());
        assert_eq!(handles.up_projects(), vec!["p"]);
    }

    #[test]
    fn fail_on_down_propagates() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_fail_on_down(&["broken"])
            .build();
        assert!(rt.compose_down("broken").is_err());
        assert!(rt.compose_down("ok").is_ok());
        assert_eq!(handles.down_projects(), vec!["broken", "ok"]);
    }

    #[test]
    fn ensure_ready_error_propagates() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_ensure_ready_error("vm not ready")
            .build();
        let err = rt.ensure_ready().unwrap_err();
        assert!(err.to_string().contains("vm not ready"));
        assert_eq!(handles.ensure_ready_count(), 1);
    }

    #[test]
    fn validate_script_consumes_in_fifo_order() {
        let (rt, _) = MockRuntimeBuilder::new()
            .push_validate_result(Err("propagation lag".to_string()))
            .push_validate_result(Ok(()))
            .build();
        assert!(rt.compose_validate("p").is_err());
        assert!(rt.compose_validate("p").is_ok());
    }

    #[test]
    fn build_image_per_tag_error() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_build_error_for("broken:latest", "kaboom")
            .build();
        assert!(rt.build_image("broken:latest", ".", "C", &[]).is_err());
        assert!(rt.build_image("ok:latest", ".", "C", &[]).is_ok());
        assert!(handles.was_built("broken:latest"));
        assert!(handles.was_built("ok:latest"));
    }

    #[test]
    fn image_exists_default_false_and_overrides() {
        let (rt, _) = MockRuntimeBuilder::new()
            .with_image_exists("present:1", true)
            .build();
        assert!(rt.image_exists("present:1").unwrap());
        assert!(!rt.image_exists("absent:1").unwrap());
    }

    #[test]
    fn ensure_ready_script_drains_in_fifo_before_the_configured_result() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .push_ensure_ready_status_unreadable("status read failed")
            .push_ensure_ready_failure("stuck in Stopping")
            .push_ensure_ready_during_teardown()
            .build();
        let unreadable = rt.ensure_ready().unwrap_err();
        assert!(unreadable
            .downcast_ref::<super::super::VmStatusUnreadable>()
            .is_some());
        assert!(unreadable.to_string().contains("status read failed"));
        let failed = rt.ensure_ready().unwrap_err();
        assert!(failed.to_string().contains("stuck in Stopping"));
        assert!(failed
            .downcast_ref::<super::super::VmStatusUnreadable>()
            .is_none());
        let inhibited = rt.ensure_ready().unwrap_err();
        assert!(inhibited
            .downcast_ref::<super::super::EngineTearingDown>()
            .is_some());
        assert!(rt.ensure_ready().is_ok());
        assert_eq!(handles.ensure_ready_count(), 4);
    }

    #[test]
    fn image_exists_failure_queue_drains_in_fifo_before_the_configured_answer() {
        let (rt, _) = MockRuntimeBuilder::new()
            .with_image_exists("present:1", true)
            .push_image_exists_failure("first engine error")
            .push_image_exists_failure("second engine error")
            .build();
        let first = rt.image_exists("present:1").unwrap_err();
        assert!(first.to_string().contains("first engine error"));
        let second = rt.image_exists("present:1").unwrap_err();
        assert!(second.to_string().contains("second engine error"));
        assert!(rt.image_exists("present:1").unwrap());
    }

    #[test]
    fn reset_vm_error_recorded_and_counted() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_reset_vm_error("wsl --unregister failed")
            .build();
        let err = rt.reset_vm().unwrap_err();
        assert!(err.to_string().contains("wsl --unregister failed"));
        assert_eq!(handles.reset_vm_count(), 1);
    }

    #[test]
    fn successful_build_makes_image_exist_next_call() {
        let (rt, handles) = MockRuntimeBuilder::new().build();
        assert!(!rt.image_exists("fresh:1").unwrap());
        rt.build_image("fresh:1", ".", "C", &[]).unwrap();
        assert!(rt.image_exists("fresh:1").unwrap());
        assert!(handles.was_built("fresh:1"));
    }

    #[test]
    fn failed_build_does_not_make_image_exist() {
        let (rt, _) = MockRuntimeBuilder::new()
            .with_all_builds_failing("boom")
            .build();
        assert!(rt.build_image("never:1", ".", "C", &[]).is_err());
        assert!(!rt.image_exists("never:1").unwrap());
    }

    #[test]
    fn remove_images_records_call_then_returns_configured_error() {
        let (rt, handles) = MockRuntimeBuilder::new()
            .with_remove_images_error("simulated rmi failure")
            .build();
        let err = rt.remove_images(&["img:1".to_string()], true).unwrap_err();
        assert!(err.to_string().contains("simulated rmi failure"));
        let calls = handles.remove_images_calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, vec!["img:1".to_string()]);
        assert!(calls[0].1);
    }

    #[test]
    fn exec_piped_script_emits_payload_on_stdout() {
        use std::io::Read;
        use std::process::Stdio;
        let payload = "line one\nline two\n";
        let (rt, _) = MockRuntimeBuilder::new()
            .with_exec_piped_script(payload)
            .build();
        let mut cmd = rt.container_exec_piped("c", &["echo"]).unwrap();
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut out = String::new();
        child
            .stdout
            .as_mut()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        let _ = child.wait();
        assert_eq!(out, payload);
    }

    #[test]
    fn exec_piped_failure_queue_consumes_in_fifo_then_falls_back() {
        let (rt, _) = MockRuntimeBuilder::new()
            .push_exec_piped_failure("first failure stderr")
            .push_exec_piped_failure("second failure stderr")
            .build();
        let out1 = rt
            .container_exec_piped("c", &["true"])
            .unwrap()
            .output()
            .unwrap();
        assert!(!out1.status.success());
        assert!(String::from_utf8_lossy(&out1.stderr).contains("first failure stderr"));
        let out2 = rt
            .container_exec_piped("c", &["true"])
            .unwrap()
            .output()
            .unwrap();
        assert!(!out2.status.success());
        assert!(String::from_utf8_lossy(&out2.stderr).contains("second failure stderr"));
        let out3 = rt
            .container_exec_piped("c", &["true"])
            .unwrap()
            .output()
            .unwrap();
        assert!(out3.status.success());
    }

    #[test]
    fn exec_piped_hang_is_one_shot_and_spawns_live_child() {
        let (rt, _) = MockRuntimeBuilder::new()
            .with_exec_piped_hang(30)
            .with_exec_piped_script("second-call")
            .build();
        let mut first = rt.container_exec_piped("c", &["x"]).unwrap();
        let mut child = first.spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(child.try_wait().unwrap().is_none(), "first call must hang");
        child.kill().unwrap();
        child.wait().unwrap();
        let out = rt
            .container_exec_piped("c", &["x"])
            .unwrap()
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "second-call");
    }
}
