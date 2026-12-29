use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Kind of a tool call, a label for the UI. The model never sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    /// Shell command.
    Bash,
    /// File read.
    Read,
    /// File edit.
    Edit,
    /// File write.
    Write,
    /// File name search.
    Glob,
    /// Content search.
    Grep,
    /// Todo list update.
    TodoWrite,
    /// Task creation.
    TaskCreate,
    /// Task update.
    TaskUpdate,
    /// Task listing.
    TaskList,
    /// Task read.
    TaskGet,
    /// Web search.
    WebSearch,
    /// Web page fetch.
    WebFetch,
    /// Subagent call.
    Agent,
    /// Workflow run.
    Workflow,
    /// Any other tool.
    Generic,
}

/// One entry of a todo list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TodoItem {
    /// What to do.
    pub content: String,
    /// Status as the harness reports it.
    pub status: String,
    /// Present-tense form of the entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_form: Option<String>,
}

/// One named argument of a workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkflowArg {
    /// Argument name.
    pub key: String,
    /// Argument value as text.
    pub value: String,
}

/// Tool input the adapter normalized for display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NormalizedToolInput {
    /// Shell command.
    Bash {
        /// The command line.
        command: String,
    },
    /// File read.
    Read {
        /// File path.
        file_path: String,
        /// First line to read.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<u64>,
        /// Number of lines to read.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u64>,
    },
    /// File edit.
    Edit {
        /// File path.
        file_path: String,
        /// Text to replace.
        old_string: String,
        /// Replacement text.
        new_string: String,
    },
    /// File write.
    Write {
        /// File path.
        file_path: String,
        /// New file content.
        content: String,
    },
    /// File name search.
    Glob {
        /// Glob pattern.
        pattern: String,
        /// Directory to search.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// Content search.
    Grep {
        /// Search pattern.
        pattern: String,
        /// Directory to search.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// File filter.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include: Option<String>,
    },
    /// Todo list update.
    TodoWrite {
        /// The whole list.
        todos: Vec<TodoItem>,
    },
    /// Task creation.
    TaskCreate {
        /// Task subject.
        subject: String,
        /// Task description.
        description: String,
        /// Present-tense form of the subject.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        active_form: Option<String>,
    },
    /// Task update.
    TaskUpdate {
        /// Task id.
        task_id: String,
        /// New status.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        /// New subject.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subject: Option<String>,
        /// New present-tense form.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        active_form: Option<String>,
    },
    /// Task listing.
    TaskList,
    /// Task read.
    TaskGet {
        /// Task id.
        task_id: String,
    },
    /// Web search.
    WebSearch {
        /// Search query.
        query: String,
    },
    /// Web page fetch.
    WebFetch {
        /// Address to fetch.
        url: String,
    },
    /// Subagent call.
    Agent {
        /// What the subagent does.
        description: String,
        /// Subagent type.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent_type: Option<String>,
        /// Set when the subagent runs in the background.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_in_background: Option<bool>,
    },
    /// Workflow run.
    Workflow {
        /// Display title.
        title: String,
        /// Description.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        /// Arguments.
        args: Vec<WorkflowArg>,
        /// Inline script.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        script: Option<String>,
        /// Script path.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        script_path: Option<String>,
        /// Run to resume from.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resume_from_run_id: Option<String>,
    },
    /// Any other tool, or an input that does not fit its kind.
    Generic {
        /// The input as the harness sent it.
        raw_json: String,
    },
}

impl NormalizedToolInput {
    /// The kind this input belongs to.
    pub fn kind(&self) -> ToolKind {
        match self {
            Self::Bash { .. } => ToolKind::Bash,
            Self::Read { .. } => ToolKind::Read,
            Self::Edit { .. } => ToolKind::Edit,
            Self::Write { .. } => ToolKind::Write,
            Self::Glob { .. } => ToolKind::Glob,
            Self::Grep { .. } => ToolKind::Grep,
            Self::TodoWrite { .. } => ToolKind::TodoWrite,
            Self::TaskCreate { .. } => ToolKind::TaskCreate,
            Self::TaskUpdate { .. } => ToolKind::TaskUpdate,
            Self::TaskList => ToolKind::TaskList,
            Self::TaskGet { .. } => ToolKind::TaskGet,
            Self::WebSearch { .. } => ToolKind::WebSearch,
            Self::WebFetch { .. } => ToolKind::WebFetch,
            Self::Agent { .. } => ToolKind::Agent,
            Self::Workflow { .. } => ToolKind::Workflow,
            Self::Generic { .. } => ToolKind::Generic,
        }
    }
}
