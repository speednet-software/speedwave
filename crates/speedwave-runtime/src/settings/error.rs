/// Why a settings operation failed.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SettingsError {
    /// The edit changes a field the organization sets.
    #[error("{field} is set by your organization and cannot be changed")]
    Locked {
        /// Dotted path of the locked field.
        field: String,
    },
    /// A settings file is not valid JSON or does not match its shape.
    #[error("{file} is not valid at line {line}, column {column}: {reason}")]
    Corrupt {
        /// Path of the file.
        file: String,
        /// Line of the error, counted from 1.
        line: usize,
        /// Column of the error, counted from 1.
        column: usize,
        /// What the parser found.
        reason: String,
    },
    /// A file or a merged result has a well-formed shape and a value that is not allowed.
    #[error("{file} is invalid: {reason}")]
    Invalid {
        /// Path of the file, or a description of the merged result.
        file: String,
        /// What is wrong.
        reason: String,
    },
    /// The edit goes beyond a browser limit of the organization.
    #[error("{0}")]
    BrowserLimit(speedwave_browser_policy::InvalidSettings),
    /// The project is not in the project registry.
    #[error("project '{0}' is not registered")]
    UnknownProject(String),
    /// A file could not be read, written or locked.
    #[error("{file}: {reason}")]
    Io {
        /// Path of the file.
        file: String,
        /// What the operating system reported.
        reason: String,
    },
}

impl SettingsError {
    pub(super) fn corrupt(file: &std::path::Path, error: &serde_json::Error) -> Self {
        let reason = error.to_string();
        Self::Corrupt {
            file: file.display().to_string(),
            line: error.line(),
            column: error.column(),
            reason: reason
                .rsplit_once(" at line ")
                .map_or(reason.as_str(), |(head, _)| head)
                .to_string(),
        }
    }

    pub(super) fn invalid(file: &std::path::Path, reason: impl std::fmt::Display) -> Self {
        Self::Invalid {
            file: file.display().to_string(),
            reason: reason.to_string(),
        }
    }

    pub(super) fn io(file: &std::path::Path, error: impl std::fmt::Display) -> Self {
        Self::Io {
            file: file.display().to_string(),
            reason: error.to_string(),
        }
    }
}
