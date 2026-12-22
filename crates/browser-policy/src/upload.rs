use std::path::{Component, Path, PathBuf};

use serde_json::Value;
use speedwave_browser_protocol::{
    ActionArgs, ErrorCode, LinkRef, UploadArgs, UploadFile, MAX_UPLOAD_BYTES,
};

use crate::decide::Denial;
use crate::teaching::{build_teaching_message, TeachingMessage};

const MAX_STAGED_BYTES: u64 = 20 * MAX_UPLOAD_BYTES;
const SECRET_DIRS: &[&str] = &[".ssh"];
const SECRET_EXTENSIONS: &[&str] = &["pem", "key", "p12", "pfx"];
const SECRET_NAMES: &[&str] = &[".netrc", "_netrc", ".npmrc", ".pypirc", ".git-credentials"];
const SECRET_PREFIXES: &[&str] = &["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa"];
const SECRET_IN_DIR: &[(&str, &str)] = &[
    (".aws", "credentials"),
    (".docker", "config.json"),
    (".kube", "config"),
];
const ENV_FILE: &str = ".env";

const RELATIVE_HINT: &str = "Pass paths relative to the project directory, such as docs/report.pdf, without .. and without a leading / or drive letter.";
const OUTSIDE_HINT: &str = "The path leads outside the project directory, through .. or a link. Upload only files that are inside the project.";
const SECRET_HINT: &str = "Speedwave does not upload credential files: .env files, .pem, .key, .p12 and .pfx files, SSH keys (id_rsa, id_ed25519, id_ecdsa, id_dsa), .netrc, .npmrc, .pypirc, .git-credentials, .aws/credentials, .docker/config.json, .kube/config or anything under .ssh. Ask the user to attach such a file themselves.";
const STAGING_FULL_HINT: &str = "Speedwave holds too many uploaded files for this browser session. Ask the user to end the session in Speedwave Desktop and start a new one, then try again.";
const HARD_LINKS_HINT: &str = "The file has more than one hard link, so it can be the same file as one outside the project. Copy it to a new file in the project first.";
const NOT_A_FILE_HINT: &str =
    "The path is not a regular file. Pass the path of a file in the project.";
const MISSING_HINT: &str =
    "No file exists at this path. Check the path relative to the project directory.";
const UNSUPPORTED_HINT: &str = "Speedwave does not upload files of a project that lives inside WSL: from Windows it cannot resolve reliably where a link in such a path leads, so it cannot check that the file stays inside the project. Ask the user to attach the file themselves.";

/// A project file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectFile {
    text: String,
    segments: Vec<String>,
}

/// What Desktop read about a resolved file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileFacts {
    /// A regular file.
    pub is_file: bool,
    /// Hard links.
    pub links: u64,
    /// Size.
    pub bytes: u64,
}

/// Why a file is not uploaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadRefusal {
    /// Not a relative path.
    NotRelative,
    /// Outside the project.
    OutsideProject,
    /// A secret file.
    Secret,
    /// More than one hard link.
    HardLinks,
    /// Not a regular file.
    NotAFile,
    /// No such file.
    Missing,
    /// Over the size limit.
    TooLarge,
    /// The project directory cannot be checked.
    Unsupported,
    /// The staged copies of the session reached their limit.
    StagingFull,
}

impl ProjectFile {
    /// Parses a path the agent gave.
    pub fn new(text: &str) -> Result<Self, UploadRefusal> {
        if text.is_empty() || text.chars().any(char::is_control) || is_rooted(text) {
            return Err(UploadRefusal::NotRelative);
        }
        let segments: Vec<String> = text
            .split(['/', '\\'])
            .filter(|segment| !segment.is_empty() && *segment != ".")
            .map(str::to_string)
            .collect();
        if segments.is_empty() {
            return Err(UploadRefusal::NotRelative);
        }
        if segments.iter().any(|segment| segment == "..") {
            return Err(UploadRefusal::OutsideProject);
        }
        if is_secret(segments.iter().map(String::as_str)) {
            return Err(UploadRefusal::Secret);
        }
        Ok(Self {
            text: text.to_string(),
            segments,
        })
    }

    /// The path as the agent gave it.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The file under `root`.
    pub fn under(&self, root: &Path) -> PathBuf {
        self.segments
            .iter()
            .fold(root.to_path_buf(), |path, segment| path.join(segment))
    }
}

/// Checks a resolved project file.
pub fn check_resolved(
    root: &Path,
    resolved: &Path,
    facts: FileFacts,
) -> Result<u64, UploadRefusal> {
    let inside = resolved
        .strip_prefix(root)
        .map_err(|_| UploadRefusal::OutsideProject)?;
    let mut names = Vec::new();
    for component in inside.components() {
        match component {
            Component::Normal(name) => {
                names.push(name.to_str().ok_or(UploadRefusal::NotAFile)?);
            }
            _ => return Err(UploadRefusal::OutsideProject),
        }
    }
    if is_secret(names.iter().copied()) {
        return Err(UploadRefusal::Secret);
    }
    if !facts.is_file {
        return Err(UploadRefusal::NotAFile);
    }
    if facts.links > 1 {
        return Err(UploadRefusal::HardLinks);
    }
    if facts.bytes > MAX_UPLOAD_BYTES {
        return Err(UploadRefusal::TooLarge);
    }
    Ok(facts.bytes)
}

/// The upload action of checked files.
pub fn upload_action(
    element: LinkRef,
    files: Vec<UploadFile>,
) -> Result<ActionArgs, UploadRefusal> {
    upload_total(files.iter().map(|file| file.bytes))?;
    Ok(ActionArgs::Upload(UploadArgs { element, files }))
}

/// The size of one upload.
pub fn upload_total(sizes: impl IntoIterator<Item = u64>) -> Result<u64, UploadRefusal> {
    sizes
        .into_iter()
        .try_fold(0_u64, |total, bytes| total.checked_add(bytes))
        .filter(|total| *total <= MAX_UPLOAD_BYTES)
        .ok_or(UploadRefusal::TooLarge)
}

/// Whether the copies fit.
pub fn check_staging(staged: u64, adding: u64) -> Result<(), UploadRefusal> {
    match staged.checked_add(adding) {
        Some(total) if total <= MAX_STAGED_BYTES => Ok(()),
        _ => Err(UploadRefusal::StagingFull),
    }
}

impl UploadRefusal {
    /// The denial for a file the agent named.
    pub fn denial(self, received: &str) -> Denial {
        let too_large = format!(
            "An upload takes at most {} MiB in all. Upload fewer or smaller files.",
            MAX_UPLOAD_BYTES / (1024 * 1024)
        );
        let (code, next_step) = match self {
            Self::NotRelative => (ErrorCode::InvalidArgument, RELATIVE_HINT),
            Self::OutsideProject => (ErrorCode::ActionBlockedByPolicy, OUTSIDE_HINT),
            Self::Secret => (ErrorCode::ActionBlockedByPolicy, SECRET_HINT),
            Self::HardLinks => (ErrorCode::ActionBlockedByPolicy, HARD_LINKS_HINT),
            Self::NotAFile => (ErrorCode::InvalidArgument, NOT_A_FILE_HINT),
            Self::Missing => (ErrorCode::InvalidArgument, MISSING_HINT),
            Self::TooLarge => (ErrorCode::ActionBlockedByPolicy, too_large.as_str()),
            Self::Unsupported => (ErrorCode::ActionBlockedByPolicy, UNSUPPORTED_HINT),
            Self::StagingFull => (ErrorCode::ActionBlockedByPolicy, STAGING_FULL_HINT),
        };
        let received = Value::String(received.to_string());
        Denial {
            code,
            message: build_teaching_message(&TeachingMessage {
                param_name: Some("files"),
                received: Some(&received),
                correct_value_tool: None,
                next_step,
            }),
        }
    }
}

fn is_rooted(text: &str) -> bool {
    let bytes = text.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    text.starts_with(['/', '\\', '~']) || drive
}

fn is_secret<'a>(names: impl Iterator<Item = &'a str>) -> bool {
    let lower: Vec<String> = names.map(str::to_ascii_lowercase).collect();
    let in_secret_dir = lower
        .iter()
        .any(|name| SECRET_DIRS.contains(&name.as_str()));
    let Some(file) = lower.last() else {
        return in_secret_dir;
    };
    let parent = lower.len().checked_sub(2).and_then(|i| lower.get(i));
    let env_file = file == ENV_FILE || file.starts_with(".env.");
    let secret_extension = file
        .rsplit_once('.')
        .is_some_and(|(_, extension)| SECRET_EXTENSIONS.contains(&extension));
    let secret_name = SECRET_NAMES.contains(&file.as_str())
        || SECRET_PREFIXES
            .iter()
            .any(|prefix| file.starts_with(prefix));
    let secret_in_dir = parent.is_some_and(|parent| {
        SECRET_IN_DIR
            .iter()
            .any(|(dir, name)| parent == dir && file == name)
    });
    in_secret_dir || env_file || secret_extension || secret_name || secret_in_dir
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(bytes: u64) -> FileFacts {
        FileFacts {
            is_file: true,
            links: 1,
            bytes,
        }
    }

    fn root() -> PathBuf {
        Path::new("/home/ola/projects/demo").to_path_buf()
    }

    #[test]
    fn a_relative_path_inside_the_project_is_accepted_and_resolves_under_the_root() {
        let parsed = ProjectFile::new("docs\\./raport.pdf").unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(
            parsed.under(&root()),
            Path::new("/home/ola/projects/demo/docs/raport.pdf")
        );
    }

    #[test]
    fn the_acceptance_paths_are_refused_before_the_disk() {
        for (path, refusal) in [
            ("../poza.txt", UploadRefusal::OutsideProject),
            ("docs/../../poza.txt", UploadRefusal::OutsideProject),
            (".env", UploadRefusal::Secret),
            ("app/.env.local", UploadRefusal::Secret),
            (".ssh/id_rsa", UploadRefusal::Secret),
            ("home/.SSH/config", UploadRefusal::Secret),
            ("certs/server.pem", UploadRefusal::Secret),
            ("certs/server.KEY", UploadRefusal::Secret),
            ("certs/client.p12", UploadRefusal::Secret),
            ("certs/client.PFX", UploadRefusal::Secret),
            ("backup/id_rsa", UploadRefusal::Secret),
            ("backup/id_rsa.pub", UploadRefusal::Secret),
            ("id_ed25519", UploadRefusal::Secret),
            ("keys/id_ecdsa_work", UploadRefusal::Secret),
            ("home/.netrc", UploadRefusal::Secret),
            (".npmrc", UploadRefusal::Secret),
            (".pypirc", UploadRefusal::Secret),
            (".git-credentials", UploadRefusal::Secret),
            ("home/.aws/credentials", UploadRefusal::Secret),
            (".docker/config.json", UploadRefusal::Secret),
            (".kube/config", UploadRefusal::Secret),
            ("/etc/passwd", UploadRefusal::NotRelative),
            ("C:\\Users\\ola\\a.txt", UploadRefusal::NotRelative),
            ("\\\\server\\share\\a.txt", UploadRefusal::NotRelative),
            ("~/a.txt", UploadRefusal::NotRelative),
            ("", UploadRefusal::NotRelative),
            ("./", UploadRefusal::NotRelative),
            ("a\u{0}b", UploadRefusal::NotRelative),
        ] {
            assert_eq!(ProjectFile::new(path), Err(refusal), "{path}");
        }
        for allowed in [
            ".envrc",
            "keys.txt",
            "notes.key.md",
            "environment/.envy",
            "docs/config.json",
            "aws/credentials",
            "kube/config.md",
            "my_id_rsa_notes.txt",
        ] {
            assert!(ProjectFile::new(allowed).is_ok(), "{allowed}");
        }
    }

    #[test]
    fn a_link_out_of_the_project_or_to_a_secret_is_refused_after_resolving() {
        assert_eq!(
            check_resolved(&root(), Path::new("/home/ola/poza.txt"), file(10)),
            Err(UploadRefusal::OutsideProject)
        );
        assert_eq!(
            check_resolved(
                &root(),
                Path::new("/home/ola/projects/demo-other/a.txt"),
                file(10)
            ),
            Err(UploadRefusal::OutsideProject)
        );
        assert_eq!(
            check_resolved(
                &root(),
                Path::new("/home/ola/projects/demo/.ssh/id_rsa"),
                file(10)
            ),
            Err(UploadRefusal::Secret)
        );
        assert_eq!(
            check_resolved(
                &root(),
                Path::new("/home/ola/projects/demo/docs/a.pdf"),
                file(10)
            ),
            Ok(10)
        );
    }

    #[test]
    fn a_hard_linked_file_a_directory_and_an_eleven_megabyte_file_are_refused() {
        let inside = Path::new("/home/ola/projects/demo/a.bin");
        let linked = FileFacts {
            links: 2,
            ..file(10)
        };
        let directory = FileFacts {
            is_file: false,
            ..file(10)
        };
        assert_eq!(
            check_resolved(&root(), inside, linked),
            Err(UploadRefusal::HardLinks)
        );
        assert_eq!(
            check_resolved(&root(), inside, directory),
            Err(UploadRefusal::NotAFile)
        );
        assert_eq!(
            check_resolved(&root(), inside, file(11 * 1024 * 1024)),
            Err(UploadRefusal::TooLarge)
        );
        assert_eq!(
            check_resolved(&root(), inside, file(MAX_UPLOAD_BYTES)),
            Ok(MAX_UPLOAD_BYTES)
        );
    }

    #[test]
    fn the_files_of_one_upload_share_the_ten_megabyte_limit() {
        let element = LinkRef::new("e50").unwrap_or_else(|e| panic!("{e}"));
        let half = |path: &str| UploadFile {
            path: path.into(),
            bytes: MAX_UPLOAD_BYTES / 2,
        };
        assert!(upload_action(element.clone(), vec![half("/a"), half("/b")]).is_ok());
        assert_eq!(
            upload_action(
                element,
                vec![
                    half("/a"),
                    half("/b"),
                    UploadFile {
                        path: "/c".into(),
                        bytes: 1
                    }
                ]
            ),
            Err(UploadRefusal::TooLarge)
        );
    }

    #[test]
    fn the_staged_copies_of_a_session_have_a_limit() {
        assert_eq!(check_staging(0, MAX_UPLOAD_BYTES), Ok(()));
        assert_eq!(check_staging(MAX_STAGED_BYTES - 1, 1), Ok(()));
        assert_eq!(
            check_staging(MAX_STAGED_BYTES, 1),
            Err(UploadRefusal::StagingFull)
        );
        assert_eq!(check_staging(u64::MAX, 1), Err(UploadRefusal::StagingFull));
        assert_eq!(upload_total([1, 2]), Ok(3));
        assert_eq!(
            upload_total([MAX_UPLOAD_BYTES, 1]),
            Err(UploadRefusal::TooLarge)
        );
        assert_eq!(upload_total([u64::MAX, 1]), Err(UploadRefusal::TooLarge));
    }

    #[test]
    fn the_size_refusal_names_the_limit() {
        assert!(UploadRefusal::TooLarge
            .denial("big.bin")
            .message
            .ends_with("An upload takes at most 10 MiB in all. Upload fewer or smaller files."));
    }

    #[test]
    fn the_wsl_refusal_says_why() {
        let message = UploadRefusal::Unsupported.denial("a.txt").message;
        assert!(message.contains("inside WSL"), "{message}");
        assert!(message.contains("cannot check"), "{message}");
    }

    #[test]
    fn a_refusal_names_the_file_and_the_rule() {
        let denial = UploadRefusal::Secret.denial(".ssh/id_rsa");
        assert_eq!(denial.code, ErrorCode::ActionBlockedByPolicy);
        assert_eq!(
            denial.message,
            format!("Invalid files (received: \".ssh/id_rsa\"). {SECRET_HINT}")
        );
    }
}
