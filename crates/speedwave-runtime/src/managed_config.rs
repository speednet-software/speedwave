use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
enum BuildFlavour {
    Debug,
    Release,
}

impl BuildFlavour {
    fn current() -> Self {
        if cfg!(debug_assertions) {
            Self::Debug
        } else {
            Self::Release
        }
    }

    fn allows_http(self) -> bool {
        matches!(self, Self::Debug)
    }

    fn policy_file_name(self, data_dir: &Path) -> String {
        match self {
            Self::Debug => crate::consts::managed_config_file_name(Some(data_dir)),
            Self::Release => crate::consts::managed_config_file_name(None),
        }
    }
}

pub(crate) struct PolicySource {
    pub(crate) path: PathBuf,
    pub(crate) allows_http: bool,
}

pub(crate) fn policy_source(data_dir: &Path) -> anyhow::Result<Option<PolicySource>> {
    Ok(policy_source_in(
        managed_config_dir()?.as_deref(),
        data_dir,
        BuildFlavour::current(),
    ))
}

pub(crate) fn policy_file_label(data_dir: &Path) -> String {
    policy_source(data_dir).ok().flatten().map_or_else(
        || crate::consts::managed_config_file_name(None),
        |source| source.path.display().to_string(),
    )
}

fn policy_source_in(
    dir: Option<&Path>,
    data_dir: &Path,
    flavour: BuildFlavour,
) -> Option<PolicySource> {
    dir.map(|dir| PolicySource {
        path: dir.join(flavour.policy_file_name(data_dir)),
        allows_http: flavour.allows_http(),
    })
}

fn managed_config_dir() -> anyhow::Result<Option<PathBuf>> {
    if cfg!(any(test, feature = "test-support")) {
        return Ok(None);
    }
    system_managed_config_dir()
}

fn system_managed_config_dir() -> anyhow::Result<Option<PathBuf>> {
    let vendor = crate::consts::MANAGED_CONFIG_VENDOR_DIR;
    #[cfg(target_os = "macos")]
    {
        Ok(Some(
            PathBuf::from("/Library/Application Support").join(vendor),
        ))
    }
    #[cfg(target_os = "windows")]
    {
        Ok(Some(program_data_dir()?.join(vendor)))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = vendor;
        Ok(None)
    }
}

#[cfg(target_os = "windows")]
#[expect(
    unsafe_code,
    reason = "Win32 FFI boundary: SHGetKnownFolderPath, SAFETY documented inline"
)]
fn program_data_dir() -> anyhow::Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Globalization::lstrlenW;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramData, SHGetKnownFolderPath};

    // SAFETY: FOLDERID_ProgramData is a valid known-folder id; on S_OK `raw` points
    unsafe {
        let mut raw: *mut u16 = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(&FOLDERID_ProgramData, 0, std::ptr::null_mut(), &mut raw);
        if hr < 0 || raw.is_null() {
            return Err(anyhow::anyhow!(
                "SHGetKnownFolderPath(ProgramData) failed: 0x{hr:08x}"
            ));
        }
        let len = lstrlenW(raw as *const u16) as usize;
        let path = std::ffi::OsString::from_wide(std::slice::from_raw_parts(raw, len));
        CoTaskMemFree(raw as *const _);
        Ok(PathBuf::from(path))
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;

    const ALL_POLICY_FILES: [&str; 3] = [
        "managed-config.json",
        "managed-config-dev.json",
        "managed-config-test1.json",
    ];

    fn file_read_from(
        flavour: BuildFlavour,
        data_dir: &str,
        present_files: &[&str],
    ) -> Option<String> {
        let tmp = tempfile::tempdir().unwrap();
        for file in present_files {
            std::fs::write(tmp.path().join(file), file).unwrap();
        }
        policy_source_in(Some(tmp.path()), Path::new(data_dir), flavour)
            .filter(|source| source.path.exists())
            .map(|source| std::fs::read_to_string(source.path).unwrap())
    }

    #[test]
    fn release_build_reads_only_the_regular_file_whatever_the_instance() {
        for data_dir in [
            "/home/u/.speedwave",
            "/home/u/.speedwave-dev",
            "/opt/sw-test",
        ] {
            assert_eq!(
                file_read_from(BuildFlavour::Release, data_dir, &ALL_POLICY_FILES),
                Some("managed-config.json".to_string()),
                "{data_dir}"
            );
            assert_eq!(
                file_read_from(
                    BuildFlavour::Release,
                    data_dir,
                    &["managed-config-dev.json", "managed-config-test1.json"]
                ),
                None,
                "{data_dir}"
            );
        }
    }

    #[test]
    fn debug_build_without_an_instance_reads_the_regular_file() {
        assert_eq!(
            file_read_from(BuildFlavour::Debug, "/home/u/.speedwave", &ALL_POLICY_FILES),
            Some("managed-config.json".to_string())
        );
    }

    #[test]
    fn debug_build_of_the_dev_instance_reads_only_the_dev_file() {
        assert_eq!(
            file_read_from(
                BuildFlavour::Debug,
                "/home/u/.speedwave-dev",
                &ALL_POLICY_FILES
            ),
            Some("managed-config-dev.json".to_string())
        );
    }

    #[test]
    fn debug_build_of_a_named_instance_reads_only_its_own_file() {
        assert_eq!(
            file_read_from(
                BuildFlavour::Debug,
                "/home/u/.speedwave-test1",
                &ALL_POLICY_FILES
            ),
            Some("managed-config-test1.json".to_string())
        );
    }

    #[test]
    fn debug_build_of_a_custom_data_dir_reads_the_file_of_its_basename() {
        assert_eq!(
            file_read_from(
                BuildFlavour::Debug,
                "/opt/sw-test",
                &["managed-config.json", "managed-config-sw-test.json"]
            ),
            Some("managed-config-sw-test.json".to_string())
        );
    }

    #[test]
    fn debug_build_of_an_instance_without_its_own_file_has_no_policy() {
        assert_eq!(
            file_read_from(
                BuildFlavour::Debug,
                "/home/u/.speedwave-test1",
                &["managed-config.json", "managed-config-dev.json"]
            ),
            None
        );
        assert_eq!(
            file_read_from(
                BuildFlavour::Debug,
                "/home/u/.speedwave-dev",
                &["managed-config.json", "managed-config-test1.json"]
            ),
            None
        );
    }
}
