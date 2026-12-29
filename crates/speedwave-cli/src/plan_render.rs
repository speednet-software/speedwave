use speedwave_runtime::api::settings::Plan;

struct PlanView<'a> {
    restarts: Vec<(&'a str, &'a str)>,
    changes: Vec<(&'a str, &'a str)>,
    note: Option<&'a str>,
}

impl<'a> From<&'a Plan> for PlanView<'a> {
    fn from(plan: &'a Plan) -> Self {
        Self {
            restarts: plan
                .services
                .iter()
                .filter_map(|service| {
                    service
                        .restart_needed
                        .as_ref()
                        .map(|needed| (service.service.as_str(), needed.reason.as_str()))
                })
                .collect(),
            changes: plan
                .changes
                .iter()
                .map(|change| (change.service.as_str(), change.input.as_str()))
                .collect(),
            note: plan.note.as_deref(),
        }
    }
}

pub(crate) fn render_plan(plan: &Plan) -> String {
    render(&PlanView::from(plan))
}

pub(crate) fn has_pending(plan: &Plan) -> bool {
    !PlanView::from(plan).restarts.is_empty()
}

pub(crate) fn render_applied(applied: &[String], note: Option<&str>, images_built: u32) -> String {
    let mut lines = vec!["Applied services:".to_string()];
    lines.extend(applied.iter().map(|service| format!("  {service}")));
    if images_built > 0 {
        lines.push(format!("images built: {images_built}"));
    }
    lines.extend(note.map(str::to_string));
    lines.join("\n")
}

fn render(view: &PlanView<'_>) -> String {
    let mut lines = Vec::new();
    if view.restarts.is_empty() {
        lines.push("No pending changes.".to_string());
    } else {
        lines.push("Services to recreate:".to_string());
        lines.extend(
            view.restarts
                .iter()
                .map(|(service, reason)| format!("  {service}: {reason}")),
        );
    }
    if !view.changes.is_empty() {
        lines.push("Changed inputs:".to_string());
        lines.extend(
            view.changes
                .iter()
                .map(|(service, input)| format!("  {service}: {input}")),
        );
    }
    lines.extend(view.note.map(str::to_string));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view<'a>(
        restarts: &[(&'a str, &'a str)],
        changes: &[(&'a str, &'a str)],
        note: Option<&'a str>,
    ) -> PlanView<'a> {
        PlanView {
            restarts: restarts.to_vec(),
            changes: changes.to_vec(),
            note,
        }
    }

    #[test]
    fn a_plan_without_restarts_says_there_is_nothing_pending() {
        assert_eq!(render(&view(&[], &[], None)), "No pending changes.");
    }

    #[test]
    fn services_and_changed_inputs_are_listed_under_their_headings() {
        let text = render(&view(
            &[("claude", "zmieniono: env"), ("mcp-hub", "brak wpisu")],
            &[("claude", "env")],
            None,
        ));
        assert_eq!(
            text,
            "Services to recreate:\n  claude: zmieniono: env\n  mcp-hub: brak wpisu\nChanged inputs:\n  claude: env"
        );
    }

    #[test]
    fn the_changed_inputs_heading_is_left_out_without_changes() {
        let text = render(&view(&[("claude", "brak wpisu")], &[], None));
        assert_eq!(text, "Services to recreate:\n  claude: brak wpisu");
    }

    #[test]
    fn the_note_closes_the_plan() {
        let text = render(&view(
            &[("claude", "brak wpisu")],
            &[],
            Some("zadziała przy następnym starcie"),
        ));
        assert_eq!(
            text,
            "Services to recreate:\n  claude: brak wpisu\nzadziała przy następnym starcie"
        );
    }

    #[test]
    fn applied_services_images_and_note_are_listed() {
        let applied = vec!["claude".to_string(), "mcp-hub".to_string()];
        assert_eq!(
            render_applied(&applied, None, 0),
            "Applied services:\n  claude\n  mcp-hub"
        );
        assert_eq!(
            render_applied(&applied, Some("a note"), 2),
            "Applied services:\n  claude\n  mcp-hub\nimages built: 2\na note"
        );
    }
}
