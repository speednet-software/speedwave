use speedwave_harness_protocol::PermissionDecision;

const SAFETY_CHECK_DECLINED: &str = "Speedwave runs Claude Code with no one to approve a tool call, so it declines every call Claude Code's safety check holds for manual approval. Run it with an explicit, resolved target, or ask the user to run it themselves";

pub(super) struct PermissionAsk {
    pub(super) request_id: String,
    pub(super) tool_name: String,
    pub(super) held_reason: Option<String>,
}

pub(super) fn decide(ask: &PermissionAsk) -> PermissionDecision {
    match &ask.held_reason {
        Some(reason) => {
            log::warn!(
                "declined a {} call that Claude Code's safety check holds for approval (reason of {} chars)",
                ask.tool_name,
                reason.chars().count()
            );
            PermissionDecision::Deny {
                message: format!("{SAFETY_CHECK_DECLINED}. Claude Code's reason: {reason}"),
            }
        }
        None => PermissionDecision::Allow,
    }
}
