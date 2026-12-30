use std::path::{Path, PathBuf};

use speedwave_claude_code_adapter::{read_conversation, session_dir};
use speedwave_harness_protocol::HistoryMessage;

pub use speedwave_claude_code_adapter::{
    summarize_transcript_head, TranscriptHead, TranscriptTail,
};

use crate::claude_home::claude_config_dir;

/// Conversation that Claude Code recorded for a session of a project, as harness history messages.
pub fn claude_code_conversation(
    data_dir: &Path,
    project: &str,
    session_id: &str,
) -> anyhow::Result<Vec<HistoryMessage>> {
    read_conversation(&claude_config_dir(data_dir, project), session_id)
        .map_err(|e| anyhow::anyhow!("cannot read session {session_id}: {e}"))
}

/// Directory that holds the session transcripts Claude Code wrote for a project.
pub fn claude_code_sessions_dir(data_dir: &Path, project: &str) -> PathBuf {
    session_dir(&claude_config_dir(data_dir, project))
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use speedwave_harness_protocol::HistoryRole;

    const SESSION: &str = "abcdef01-2345-6789-abcd-ef0123456789";

    #[test]
    fn the_sessions_dir_is_the_workspace_dir_under_the_project_config_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp
            .path()
            .join(crate::consts::CLAUDE_HOME_SUBDIR)
            .join("acme")
            .join(".claude")
            .join("projects")
            .join("-workspace");
        std::fs::create_dir_all(&workspace).unwrap();

        assert_eq!(claude_code_sessions_dir(tmp.path(), "acme"), workspace);
    }

    #[test]
    fn the_sessions_dir_of_an_unused_project_is_the_default_path() {
        let data_dir = PathBuf::from("/opt/custom-speedwave");

        assert_eq!(
            claude_code_sessions_dir(&data_dir, "proj"),
            PathBuf::from("/opt/custom-speedwave/claude-home/proj/.claude/projects/-workspace")
        );
    }

    #[test]
    fn a_recorded_session_is_read_as_harness_messages() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = claude_code_sessions_dir(tmp.path(), "proj");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{SESSION}.jsonl")),
            r#"{"type":"user","message":{"role":"user","content":"hello"}}"#,
        )
        .unwrap();

        let messages = claude_code_conversation(tmp.path(), "proj", SESSION).unwrap();

        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].role, HistoryRole::User);
        assert_eq!(messages[0].content, "hello");
    }

    #[test]
    fn a_missing_session_is_an_error_naming_the_session() {
        let tmp = tempfile::tempdir().unwrap();

        let error = claude_code_conversation(tmp.path(), "proj", SESSION).unwrap_err();

        assert!(error.to_string().contains(SESSION), "{error}");
    }

    #[test]
    fn a_session_id_that_is_not_a_uuid_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();

        assert!(claude_code_conversation(tmp.path(), "proj", "../escape").is_err());
    }
}
