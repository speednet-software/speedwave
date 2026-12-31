#![expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]

use super::applied::{self, AppliedState};
use super::apply::{run_in, Applied, ApplyError, ApplyInput, Intent};
use super::managed::test_support::organization;
use super::managed::Managed;
use super::plan::{self, Computed, Env, StackProbe};
use crate::bundle::BundleManifest;
use crate::compose::{self, HostBridgesInfo};
use crate::config::{IntegrationConfig, IntegrationsConfig};
use crate::runtime::mock_runtime::{MockHandles, MockRuntimeBuilder};
use crate::runtime::LockedRuntime;

pub(crate) fn layers_under_policy(
    data_dir: &std::path::Path,
    project: &str,
    policy: &str,
) -> super::Layers {
    super::layers_with(data_dir, &organization(policy), project).unwrap()
}

pub(super) struct Probe(pub(super) bool);

impl StackProbe for Probe {
    fn runs(&self, _project: &str) -> bool {
        self.0
    }
}

pub(super) struct Fixture {
    pub(super) data: tempfile::TempDir,
    _project_dir: tempfile::TempDir,
    pub(super) build_root: tempfile::TempDir,
    pub(super) project: String,
    pub(super) bundle: BundleManifest,
    pub(super) bridges: HostBridgesInfo,
    pub(super) organization: Managed,
}

impl Fixture {
    pub(super) fn new(project: &str, integrations: &[&str]) -> Self {
        let data = tempfile::tempdir().unwrap();
        let project_dir = tempfile::tempdir().unwrap();
        super::register_project_in(data.path(), project, project_dir.path().to_str().unwrap())
            .unwrap();
        super::update_in(data.path(), project, |settings| {
            let mut llm = crate::config::LlmConfig::default();
            crate::config::migrate_llm(&mut llm, crate::config::AnthropicEvidence::Oauth);
            settings.claude = Some(crate::config::ClaudeOverrides {
                llm: Some(llm),
                ..Default::default()
            });
        })
        .unwrap();
        let fixture = Self {
            data,
            _project_dir: project_dir,
            build_root: tempfile::tempdir().unwrap(),
            project: project.to_string(),
            bundle: BundleManifest::for_tests("bundle-a"),
            bridges: HostBridgesInfo::default(),
            organization: Managed::default(),
        };
        fixture.enable(integrations);
        fixture
    }

    pub(super) fn enable(&self, names: &[&str]) {
        let toggle = || {
            Some(IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            })
        };
        super::update_in(self.data.path(), &self.project, |settings| {
            let mut integrations = IntegrationsConfig::default();
            for name in names {
                match *name {
                    "redmine" => integrations.redmine = toggle(),
                    "slack" => integrations.slack = toggle(),
                    "office" => integrations.office = toggle(),
                    other => panic!("unknown integration {other}"),
                }
            }
            settings.integrations = Some(integrations);
        })
        .unwrap();
    }

    pub(super) fn env(&self) -> Env<'_> {
        Env {
            data_dir: self.data.path(),
            bridges: &self.bridges,
            bundle: &self.bundle,
            managed: Some(&self.organization),
        }
    }

    pub(super) fn runtime(&self) -> (LockedRuntime, MockHandles) {
        MockRuntimeBuilder::new()
            .with_data_dir(self.data.path())
            .with_image_exists_default(true)
            .build()
    }

    pub(super) fn run(
        &self,
        rt: &LockedRuntime,
        intent: &Intent,
        expected: Option<&plan::PlanId>,
        running: bool,
    ) -> Result<Applied, ApplyError> {
        let input = ApplyInput::new(intent.clone()).expecting(expected.cloned());
        self.run_input(rt, &input, running)
    }

    pub(super) fn run_input(
        &self,
        rt: &LockedRuntime,
        input: &ApplyInput<'_>,
        running: bool,
    ) -> Result<Applied, ApplyError> {
        run_in(
            &self.env(),
            self.build_root.path(),
            rt,
            &self.project,
            input,
            &Probe(running),
        )
    }

    pub(super) fn state(&self) -> Option<AppliedState> {
        applied::read(self.data.path(), &self.project)
    }

    pub(super) fn compose_file(&self) -> std::path::PathBuf {
        compose::compose_output_path_in(self.data.path(), &self.project).unwrap()
    }

    pub(super) fn write_credential(&self, service: &str, field: &str, value: &str) {
        let dir = compose::resolve_tokens_dir_in(self.data.path(), &self.project).join(service);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(field), value).unwrap();
    }

    pub(super) fn computed(&self) -> Computed {
        plan::compute(&self.env(), &self.project).unwrap()
    }
}
