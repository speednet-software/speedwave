use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};
use speedwave_browser_policy::{check_resolved, FileFacts, ProjectFile, UploadRefusal};
use speedwave_browser_protocol::{UploadFile, MAX_UPLOAD_BYTES};

const UPLOADS_DIR: &str = "uploads";
const STAGED_NAME_HEX: usize = 32;
const WSL_UNC_PREFIXES: &[&str] = &["\\\\wsl$\\", "\\\\wsl.localhost\\"];

pub(super) type Refused = (UploadRefusal, String);

pub(super) fn stage(
    browser_dir: &Path,
    project: &str,
    project_dir: &Path,
    files: &[ProjectFile],
) -> Result<Vec<UploadFile>, Refused> {
    let first = files
        .first()
        .map(|f| f.as_str().to_string())
        .unwrap_or_default();
    if is_wsl_unc(project_dir) {
        return Err((UploadRefusal::Unsupported, first));
    }
    let root = std::fs::canonicalize(project_dir).map_err(|_| (UploadRefusal::Missing, first))?;
    let staging = browser_dir.join(UPLOADS_DIR).join(project);
    files
        .iter()
        .map(|file| {
            stage_one(&root, &staging, file).map_err(|refusal| (refusal, file.as_str().to_string()))
        })
        .collect()
}

pub(super) fn clear(browser_dir: &Path) {
    let dir = browser_dir.join(UPLOADS_DIR);
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => log::warn!("the staged browser uploads could not be removed"),
    }
}

fn stage_one(root: &Path, staging: &Path, file: &ProjectFile) -> Result<UploadFile, UploadRefusal> {
    let resolved = std::fs::canonicalize(file.under(root)).map_err(|_| UploadRefusal::Missing)?;
    let mut handle = File::open(&resolved).map_err(|_| UploadRefusal::Missing)?;
    let meta = handle.metadata().map_err(|_| UploadRefusal::Missing)?;
    let facts = FileFacts {
        is_file: meta.is_file(),
        links: link_count(&handle, &meta).map_err(|_| UploadRefusal::NotAFile)?,
        bytes: meta.len(),
    };
    let bytes = check_resolved(root, &resolved, facts)?;
    let mut content = Vec::new();
    Read::by_ref(&mut handle)
        .take(MAX_UPLOAD_BYTES + 1)
        .read_to_end(&mut content)
        .map_err(|_| UploadRefusal::Missing)?;
    if u64::try_from(content.len()).ok() != Some(bytes) {
        return Err(UploadRefusal::Missing);
    }
    let name = resolved.file_name().ok_or(UploadRefusal::NotAFile)?;
    let staged = staging.join(content_key(&content)).join(name);
    write_staged(&staged, &content).map_err(|_| {
        log::warn!(
            "a browser upload could not be staged ({} bytes)",
            content.len()
        );
        UploadRefusal::Missing
    })?;
    Ok(UploadFile {
        path: staged.to_string_lossy().into_owned(),
        bytes,
    })
}

fn is_wsl_unc(dir: &Path) -> bool {
    let text = dir.to_string_lossy().to_ascii_lowercase();
    WSL_UNC_PREFIXES
        .iter()
        .any(|prefix| text.starts_with(prefix))
}

#[cfg(unix)]
fn link_count(_: &File, meta: &std::fs::Metadata) -> std::io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    Ok(meta.nlink())
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "GetFileInformationByHandle FFI; the block has a SAFETY comment"
)]
fn link_count(file: &File, _: &std::fs::Metadata) -> std::io::Result<u64> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    // SAFETY: BY_HANDLE_FILE_INFORMATION is a plain C struct of integers, for which all zero bytes are a valid value.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle belongs to `file`, which outlives the call, and `info` is a valid out pointer.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(u64::from(info.nNumberOfLinks))
}

fn content_key(content: &[u8]) -> String {
    let digest = Sha256::digest(content);
    let mut hex = String::with_capacity(STAGED_NAME_HEX);
    for byte in digest.iter() {
        if hex.len() == STAGED_NAME_HEX {
            break;
        }
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

fn write_staged(staged: &Path, content: &[u8]) -> anyhow::Result<()> {
    if staged.is_file() {
        return Ok(());
    }
    let dir = staged
        .parent()
        .ok_or_else(|| anyhow::anyhow!("a staged upload has no parent directory"))?;
    let mut owned: Vec<&Path> = dir.ancestors().take(3).collect();
    owned.reverse();
    for level in owned {
        speedwave_fs::ensure_owner_only_dir(level)?;
    }
    let mut out = File::create(staged)?;
    out.write_all(content)?;
    out.sync_all()?;
    speedwave_fs::set_owner_only(staged).map_err(anyhow::Error::msg)?;
    Ok(())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;

    struct Project {
        _tmp: tempfile::TempDir,
        browser: PathBuf,
        dir: PathBuf,
    }

    fn project() -> Project {
        let tmp = tempfile::tempdir().unwrap();
        let browser = tmp.path().join("data").join("browser");
        std::fs::create_dir_all(&browser).unwrap();
        let dir = tmp.path().join("work").join("demo");
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("docs").join("raport.pdf"), b"%PDF-1.7 report").unwrap();
        std::fs::write(tmp.path().join("work").join("poza.txt"), b"outside").unwrap();
        Project {
            _tmp: tmp,
            browser,
            dir,
        }
    }

    fn staged(p: &Project, path: &str) -> Result<Vec<UploadFile>, Refused> {
        let file = ProjectFile::new(path).map_err(|r| (r, path.to_string()))?;
        stage(&p.browser, "demo", &p.dir, &[file])
    }

    fn refusal(p: &Project, path: &str) -> UploadRefusal {
        staged(p, path).unwrap_err().0
    }

    #[test]
    fn a_project_file_is_copied_out_of_the_project_and_named_by_its_content() {
        let p = project();
        let first = staged(&p, "docs/raport.pdf").unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].bytes, 15);
        let path = PathBuf::from(&first[0].path);
        assert!(path.starts_with(p.browser.join(UPLOADS_DIR).join("demo")));
        assert_eq!(path.file_name().unwrap(), "raport.pdf");
        assert_eq!(std::fs::read(&path).unwrap(), b"%PDF-1.7 report");
        assert_eq!(staged(&p, "docs/raport.pdf").unwrap(), first);
        std::fs::write(p.dir.join("docs").join("raport.pdf"), b"changed").unwrap();
        assert_ne!(
            staged(&p, "docs/raport.pdf").unwrap()[0].path,
            first[0].path
        );
        clear(&p.browser);
        assert!(!p.browser.join(UPLOADS_DIR).exists());
    }

    #[test]
    fn the_acceptance_files_are_refused() {
        let p = project();
        std::fs::create_dir_all(p.dir.join(".ssh")).unwrap();
        std::fs::write(p.dir.join(".ssh").join("id_rsa"), b"key").unwrap();
        std::fs::write(p.dir.join(".env"), b"A=1").unwrap();
        let big = File::create(p.dir.join("big.bin")).unwrap();
        big.set_len(11 * 1024 * 1024).unwrap();
        assert_eq!(refusal(&p, "../poza.txt"), UploadRefusal::OutsideProject);
        assert_eq!(refusal(&p, ".env"), UploadRefusal::Secret);
        assert_eq!(refusal(&p, ".ssh/id_rsa"), UploadRefusal::Secret);
        assert_eq!(refusal(&p, "big.bin"), UploadRefusal::TooLarge);
        assert_eq!(refusal(&p, "missing.txt"), UploadRefusal::Missing);
        assert!(matches!(
            refusal(&p, "docs"),
            UploadRefusal::NotAFile | UploadRefusal::Missing
        ));
        assert!(!p.browser.join(UPLOADS_DIR).exists(), "nothing staged");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_project_and_a_hard_linked_file_are_refused() {
        let p = project();
        let outside = p.dir.parent().unwrap().join("poza.txt");
        std::os::unix::fs::symlink(&outside, p.dir.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(p.dir.join(".ssh"), p.dir.join("keys")).unwrap();
        std::fs::create_dir_all(p.dir.join(".ssh")).unwrap();
        std::fs::write(p.dir.join(".ssh").join("id_rsa"), b"key").unwrap();
        std::fs::hard_link(&outside, p.dir.join("twin.txt")).unwrap();
        assert_eq!(refusal(&p, "link.txt"), UploadRefusal::OutsideProject);
        assert_eq!(refusal(&p, "keys/id_rsa"), UploadRefusal::Secret);
        assert_eq!(refusal(&p, "twin.txt"), UploadRefusal::HardLinks);
    }

    #[test]
    fn a_project_inside_wsl_is_not_uploaded_from() {
        let p = project();
        let file = ProjectFile::new("a.txt").unwrap();
        let wsl = Path::new("\\\\wsl.localhost\\Ubuntu\\home\\ola\\demo");
        assert_eq!(
            stage(&p.browser, "demo", wsl, &[file]).unwrap_err().0,
            UploadRefusal::Unsupported
        );
    }
}
