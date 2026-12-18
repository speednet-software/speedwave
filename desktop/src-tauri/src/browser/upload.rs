use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};
use speedwave_browser_policy::{
    check_resolved, check_staging, upload_total, FileFacts, ProjectFile, UploadRefusal,
};
use speedwave_browser_protocol::{UploadFile, MAX_UPLOAD_BYTES};
use speedwave_runtime::api::runtime::is_wsl_unc;

const UPLOADS_DIR: &str = "uploads";
const STAGED_NAME_HEX: usize = 32;

type Refused = (UploadRefusal, String);

pub(super) struct StagedUpload {
    pub(super) file: UploadFile,
    pub(super) dir: PathBuf,
    pub(super) content: Vec<u8>,
}

struct Opened {
    handle: File,
    path: PathBuf,
    bytes: u64,
}

pub(super) fn uploads_root(browser_dir: &Path) -> PathBuf {
    browser_dir.join(UPLOADS_DIR)
}

pub(super) fn stage(
    browser_dir: &Path,
    project: &str,
    project_dir: &Path,
    files: &[ProjectFile],
) -> Result<Vec<StagedUpload>, Refused> {
    let first = files
        .first()
        .map(|f| f.as_str().to_string())
        .unwrap_or_default();
    let root = project_root(project_dir, |dir| std::fs::canonicalize(dir))
        .map_err(|r| (r, first.clone()))?;
    let opened = files
        .iter()
        .map(|file| open_checked(&root, file).map_err(|r| (r, file.as_str().to_string())))
        .collect::<Result<Vec<_>, _>>()?;
    upload_total(opened.iter().map(|o| o.bytes)).map_err(|r| (r, first))?;
    let dir = uploads_root(browser_dir).join(project);
    files
        .iter()
        .zip(opened)
        .map(|(file, opened)| read_staged(&dir, opened).map_err(|r| (r, file.as_str().to_string())))
        .collect()
}

pub(super) fn write_staged(staged: &[StagedUpload]) -> Result<(), UploadRefusal> {
    let Some(dir) = staged.first().map(|s| &s.dir) else {
        return Ok(());
    };
    let adding = staged
        .iter()
        .filter(|s| !Path::new(&s.file.path).is_file())
        .map(|s| s.file.bytes)
        .sum();
    check_staging(staged_bytes(dir), adding)?;
    for upload in staged {
        write_one(&upload.dir, Path::new(&upload.file.path), &upload.content).map_err(|_| {
            log::warn!(
                "a browser upload could not be staged ({} bytes)",
                upload.content.len()
            );
            UploadRefusal::Missing
        })?;
    }
    Ok(())
}

pub(super) fn clear(browser_dir: &Path) {
    remove(&uploads_root(browser_dir));
}

pub(super) fn clear_project(uploads: &Path, project: &str) {
    remove(&uploads.join(project));
}

fn project_root(
    project_dir: &Path,
    canonicalize: impl FnOnce(&Path) -> std::io::Result<PathBuf>,
) -> Result<PathBuf, UploadRefusal> {
    if is_wsl_unc(project_dir) {
        return Err(UploadRefusal::Unsupported);
    }
    let root = canonicalize(project_dir).map_err(|_| UploadRefusal::Missing)?;
    if is_wsl_unc(&root) {
        return Err(UploadRefusal::Unsupported);
    }
    Ok(root)
}

fn open_checked(root: &Path, file: &ProjectFile) -> Result<Opened, UploadRefusal> {
    let handle = File::open(file.under(root)).map_err(|_| UploadRefusal::Missing)?;
    let path = speedwave_fs::opened_path(&handle).map_err(|_| UploadRefusal::Missing)?;
    let meta = handle.metadata().map_err(|_| UploadRefusal::Missing)?;
    let facts = FileFacts {
        is_file: meta.is_file(),
        links: speedwave_fs::link_count(&handle).map_err(|_| UploadRefusal::NotAFile)?,
        bytes: meta.len(),
    };
    let bytes = check_resolved(root, &path, facts)?;
    Ok(Opened {
        handle,
        path,
        bytes,
    })
}

fn read_staged(dir: &Path, mut opened: Opened) -> Result<StagedUpload, UploadRefusal> {
    let mut content = Vec::new();
    Read::by_ref(&mut opened.handle)
        .take(MAX_UPLOAD_BYTES + 1)
        .read_to_end(&mut content)
        .map_err(|_| UploadRefusal::Missing)?;
    if u64::try_from(content.len()).ok() != Some(opened.bytes) {
        return Err(UploadRefusal::Missing);
    }
    let name = opened.path.file_name().ok_or(UploadRefusal::NotAFile)?;
    let staged = dir.join(content_key(&content)).join(name);
    Ok(StagedUpload {
        file: UploadFile {
            path: staged.to_string_lossy().into_owned(),
            bytes: opened.bytes,
        },
        dir: dir.to_path_buf(),
        content,
    })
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

fn staged_bytes(dir: &Path) -> u64 {
    let files = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|key| {
            std::fs::read_dir(key.path())
                .into_iter()
                .flatten()
                .flatten()
        });
    files
        .filter_map(|entry| entry.metadata().ok())
        .filter(std::fs::Metadata::is_file)
        .map(|meta| meta.len())
        .sum()
}

fn write_one(dir: &Path, staged: &Path, content: &[u8]) -> anyhow::Result<()> {
    if staged.is_file() {
        return Ok(());
    }
    let key = staged
        .parent()
        .ok_or_else(|| anyhow::anyhow!("a staged upload has no parent directory"))?;
    for level in [dir.parent().unwrap_or(dir), dir, key] {
        speedwave_fs::ensure_owner_only_dir(level)?;
    }
    let mut out = File::create(staged)?;
    out.write_all(content)?;
    out.sync_all()?;
    speedwave_fs::set_owner_only(staged).map_err(anyhow::Error::msg)?;
    Ok(())
}

fn remove(dir: &Path) {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => log::warn!("the staged browser uploads could not be removed"),
    }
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

    fn staged(p: &Project, paths: &[&str]) -> Result<Vec<StagedUpload>, Refused> {
        let files = paths
            .iter()
            .map(|path| ProjectFile::new(path).map_err(|r| (r, (*path).to_string())))
            .collect::<Result<Vec<_>, _>>()?;
        stage(&p.browser, "demo", &p.dir, &files)
    }

    fn refusal(p: &Project, path: &str) -> UploadRefusal {
        staged(p, &[path]).err().unwrap().0
    }

    #[test]
    fn a_project_file_is_read_now_and_copied_only_when_written() {
        let p = project();
        let first = staged(&p, &["docs/raport.pdf"]).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].file.bytes, 15);
        let path = PathBuf::from(&first[0].file.path);
        assert!(path.starts_with(uploads_root(&p.browser).join("demo")));
        assert_eq!(path.file_name().unwrap(), "raport.pdf");
        assert!(!path.exists(), "nothing is copied before the decision");
        std::fs::write(p.dir.join("docs").join("raport.pdf"), b"swapped").unwrap();
        write_staged(&first).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"%PDF-1.7 report",
            "the copy holds what was checked"
        );
        assert_ne!(
            staged(&p, &["docs/raport.pdf"]).unwrap()[0].file.path,
            first[0].file.path
        );
        clear_project(&uploads_root(&p.browser), "demo");
        assert!(!uploads_root(&p.browser).join("demo").exists());
        write_staged(&first).unwrap();
        clear(&p.browser);
        assert!(!uploads_root(&p.browser).exists());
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
    }

    #[test]
    fn files_that_together_pass_ten_megabytes_are_refused_before_any_read() {
        let p = project();
        for name in ["a.bin", "b.bin"] {
            File::create(p.dir.join(name))
                .unwrap()
                .set_len(6 * 1024 * 1024)
                .unwrap();
        }
        assert_eq!(
            staged(&p, &["a.bin", "b.bin"]).err().unwrap().0,
            UploadRefusal::TooLarge
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_checked_path_is_the_one_the_opened_file_has() {
        let p = project();
        let outside = p.dir.parent().unwrap().join("poza.txt");
        std::os::unix::fs::symlink(&outside, p.dir.join("link.txt")).unwrap();
        std::fs::create_dir_all(p.dir.join(".ssh")).unwrap();
        std::fs::write(p.dir.join(".ssh").join("id_rsa"), b"key").unwrap();
        std::os::unix::fs::symlink(p.dir.join(".ssh"), p.dir.join("keys")).unwrap();
        std::os::unix::fs::symlink(p.dir.join(".ssh").join("id_rsa"), p.dir.join("note.txt"))
            .unwrap();
        std::fs::hard_link(&outside, p.dir.join("twin.txt")).unwrap();
        assert_eq!(refusal(&p, "link.txt"), UploadRefusal::OutsideProject);
        assert_eq!(refusal(&p, "keys/id_rsa"), UploadRefusal::Secret);
        assert_eq!(refusal(&p, "note.txt"), UploadRefusal::Secret);
        assert_eq!(refusal(&p, "twin.txt"), UploadRefusal::HardLinks);
    }

    #[test]
    fn the_copies_of_a_session_stop_at_their_limit() {
        let p = project();
        let upload = staged(&p, &["docs/raport.pdf"]).unwrap();
        let dir = upload[0].dir.clone();
        std::fs::create_dir_all(dir.join("k")).unwrap();
        File::create(dir.join("k").join("filler.bin"))
            .unwrap()
            .set_len(20 * MAX_UPLOAD_BYTES)
            .unwrap();
        assert_eq!(write_staged(&upload), Err(UploadRefusal::StagingFull));
        assert!(!Path::new(&upload[0].file.path).exists());
    }

    #[test]
    fn a_project_dir_that_resolves_into_wsl_is_not_uploaded_from() {
        let mapped = Path::new("Z:\\demo");
        for resolved in [
            "\\\\?\\UNC\\wsl$\\Ubuntu\\home\\ola\\demo",
            "\\\\wsl.localhost\\Ubuntu\\home",
        ] {
            assert_eq!(
                project_root(mapped, |_| Ok(PathBuf::from(resolved))),
                Err(UploadRefusal::Unsupported),
                "{resolved}"
            );
        }
        assert_eq!(
            project_root(mapped, |_| Err(std::io::ErrorKind::NotFound.into())),
            Err(UploadRefusal::Missing)
        );
        let local = PathBuf::from("/Users/ola/demo");
        assert_eq!(project_root(mapped, |_| Ok(local.clone())), Ok(local));
    }

    #[test]
    fn a_project_inside_wsl_is_not_uploaded_from() {
        let p = project();
        let file = ProjectFile::new("a.txt").unwrap();
        for wsl in [
            "\\\\wsl.localhost\\Ubuntu\\home\\ola\\demo",
            "\\\\wsl$\\Ubuntu\\home\\ola\\demo",
            "\\\\?\\UNC\\wsl.localhost\\Ubuntu\\home\\ola\\demo",
            "\\\\?\\unc\\WSL$\\Ubuntu\\home",
            "//wsl.localhost/Ubuntu/home/ola/demo",
            "\\\\WSL.LOCALHOST/Ubuntu/home",
        ] {
            assert_eq!(
                stage(
                    &p.browser,
                    "demo",
                    Path::new(wsl),
                    std::slice::from_ref(&file)
                )
                .err()
                .unwrap()
                .0,
                UploadRefusal::Unsupported,
                "{wsl}"
            );
        }
    }
}
