use speedwave_runtime::api::llm_selection::{
    self, Pair, PinDeparture, ResolveError, SelectionError,
};

use crate::exit_code::UsageError;

const MODEL_UNSET: &str = "(account default)";

const LIST_COMMAND: &str = "speedwave default list";

const ASK_ADMINISTRATOR: &str = "Ask your administrator to change the policy";

pub(super) fn show(project: &str) -> anyhow::Result<()> {
    let default = llm_selection::default_choice(project).map_err(|e| refused(e, project))?;
    out!("{}", show_text(project, default.as_ref()));
    Ok(())
}

pub(super) fn list(project: &str) -> anyhow::Result<()> {
    let pairs = llm_selection::available_pairs(project).map_err(|e| refused(e, project))?;
    let default = llm_selection::default_choice(project).map_err(|e| refused(e, project))?;
    out!("{}", list_text(project, pairs.all(), default.as_ref()));
    Ok(())
}

pub(super) fn set(project: &str, harness: &str, model: &str) -> anyhow::Result<()> {
    let selection = llm_selection::set_default_selection(project, harness, model)
        .map_err(|e| refused(e, project))?;
    out!(
        "Default pair of project '{project}' is now {} with {} on the configuration '{}'.",
        selection.harness,
        selection.model.as_deref().unwrap_or(MODEL_UNSET),
        selection.configuration_id
    );
    out!("New sessions start on it. If the configuration is new or uses an Anthropic API key, run first: speedwave apply --project {project}");
    Ok(())
}

pub(super) fn refused(error: SelectionError, project: &str) -> anyhow::Error {
    let hint = match &error {
        SelectionError::Settings(_) => None,
        SelectionError::Resolve(ResolveError::HarnessBehindFlag(_)) => Some(
            "Turn it on with: speedwave settings set --machine ui.features.experimental_harnesses true (or in Speedwave Desktop: Settings, Experimental features)".to_string(),
        ),
        SelectionError::NoDefault => Some(
            "Set one with: speedwave default set <harness> <model>".to_string(),
        ),
        SelectionError::NotServed { configuration, .. } => Some(format!(
            "Make a pair of it the default with: speedwave default set <harness> <model>@{configuration}, then run: speedwave apply --project {project}"
        )),
        SelectionError::NotApplied(_) => Some(format!(
            "Apply them with: speedwave apply --project {project}"
        )),
        SelectionError::PinnedByPolicy(
            PinDeparture::ModelNotStartable(_) | PinDeparture::NoPinnedPair,
        ) => Some(ASK_ADMINISTRATOR.to_string()),
        SelectionError::PinnedByPolicy(_) => Some(format!(
            "Start the pair the policy sets with: speedwave --project {project}"
        )),
        SelectionError::Resolve(_)
        | SelectionError::NotAvailable
        | SelectionError::HarnessCannotStart(_) => {
            Some(format!("List the pairs with: {LIST_COMMAND}"))
        }
    };
    match hint {
        Some(hint) => anyhow::Error::new(UsageError::new(format!("{error}. {hint}"))),
        None => anyhow::anyhow!("{error}"),
    }
}

fn show_text(project: &str, default: Option<&Pair>) -> String {
    match default {
        Some(pair) => format!(
            "Default pair of project '{project}':\n  harness:       {}\n  model:         {}\n  configuration: {}",
            pair.harness,
            pair.model.as_deref().unwrap_or(MODEL_UNSET),
            configuration_of(pair)
        ),
        None => format!(
            "Project '{project}' has no default pair. Set one with: speedwave default set <harness> <model>"
        ),
    }
}

fn list_text(project: &str, pairs: &[Pair], default: Option<&Pair>) -> String {
    if pairs.is_empty() {
        return format!(
            "Project '{project}' has no pair to start. Add a configuration in Speedwave Desktop (project settings, LLM configurations)."
        );
    }
    let rows: Vec<[String; 4]> = pairs
        .iter()
        .map(|pair| {
            [
                pair.harness.clone(),
                pair.model
                    .clone()
                    .unwrap_or_else(|| MODEL_UNSET.to_string()),
                configuration_of(pair),
                if default == Some(pair) {
                    "(default)".to_string()
                } else {
                    String::new()
                },
            ]
        })
        .collect();
    let header = [
        "HARNESS".to_string(),
        "MODEL".to_string(),
        "CONFIGURATION".to_string(),
        String::new(),
    ];
    let widths: Vec<usize> = (0..3)
        .map(|column| {
            std::iter::once(&header)
                .chain(rows.iter())
                .map(|row| row[column].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut lines: Vec<String> = std::iter::once(&header)
        .chain(rows.iter())
        .map(|row| {
            format!(
                "{:<w0$}  {:<w1$}  {:<w2$}  {}",
                row[0],
                row[1],
                row[2],
                row[3],
                w0 = widths[0],
                w1 = widths[1],
                w2 = widths[2]
            )
            .trim_end()
            .to_string()
        })
        .collect();
    if let Some(unpinned) = default.filter(|pair| pair.model.is_none()) {
        lines.push(format!(
            "Default: {} with {MODEL_UNSET} on {}",
            unpinned.harness,
            configuration_of(unpinned)
        ));
    }
    lines.join("\n")
}

fn configuration_of(pair: &Pair) -> String {
    format!("{} ({})", pair.configuration_name, pair.configuration_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit_code::exit_code;

    fn pair(harness: &str, model: Option<&str>, id: &str, name: &str) -> Pair {
        Pair {
            harness: harness.to_string(),
            model: model.map(str::to_string),
            configuration_id: id.to_string(),
            configuration_name: name.to_string(),
        }
    }

    fn subscription(model: &str) -> Pair {
        pair(
            "claude-code",
            Some(model),
            "anthropic",
            "Anthropic subscription",
        )
    }

    #[test]
    fn a_project_without_a_default_says_how_to_set_one() {
        assert_eq!(
            show_text("acme", None),
            "Project 'acme' has no default pair. Set one with: speedwave default set <harness> <model>"
        );
    }

    #[test]
    fn the_list_aligns_the_pairs_and_marks_the_default() {
        let pairs = [
            subscription("opus"),
            subscription("sonnet"),
            pair("claude-code", Some("vendor/x"), "openrouter", "OpenRouter"),
        ];

        let text = list_text("acme", &pairs, Some(&pairs[1]));

        assert_eq!(
            text,
            "HARNESS      MODEL     CONFIGURATION\n\
             claude-code  opus      Anthropic subscription (anthropic)\n\
             claude-code  sonnet    Anthropic subscription (anthropic)  (default)\n\
             claude-code  vendor/x  OpenRouter (openrouter)"
        );
    }

    #[test]
    fn an_empty_list_points_to_the_configurations_screen() {
        let text = list_text("acme", &[], None);

        assert!(
            text.starts_with("Project 'acme' has no pair to start."),
            "{text}"
        );
    }

    #[test]
    fn a_refused_request_says_what_to_do_next() {
        let cases = [
            (
                SelectionError::Resolve(ResolveError::HarnessBehindFlag("codex".into())),
                "speedwave settings set --machine ui.features.experimental_harnesses true",
            ),
            (SelectionError::NoDefault, "speedwave default set <harness> <model>"),
            (
                SelectionError::NotServed {
                    configuration: "openrouter".into(),
                    reason: "the project serves only the default configuration".into(),
                },
                "speedwave default set <harness> <model>@openrouter, then run: speedwave apply --project acme",
            ),
            (
                SelectionError::NotApplied("the running containers wait".into()),
                "speedwave apply --project acme",
            ),
            (
                SelectionError::PinnedByPolicy(PinDeparture::Configuration("anthropic".into())),
                "Start the pair the policy sets with: speedwave --project acme",
            ),
            (
                SelectionError::PinnedByPolicy(PinDeparture::ModelNotStartable("opus".into())),
                "Ask your administrator to change the policy",
            ),
            (
                SelectionError::PinnedByPolicy(PinDeparture::NoPinnedPair),
                "Ask your administrator to change the policy",
            ),
        ];

        for (error, hint) in cases {
            let shown = error.to_string();
            let refusal = refused(error, "acme");

            let text = refusal.to_string();
            assert!(text.starts_with(&shown), "{text}");
            assert!(text.contains(hint), "{text}");
        }
    }

    #[test]
    fn a_settings_failure_is_a_plain_error() {
        let refusal = refused(SelectionError::Settings("disk full".into()), "acme");

        assert_eq!(refusal.to_string(), "disk full");
        assert_eq!(exit_code(&refusal), 1);
    }

    #[test]
    fn the_flag_the_refusal_names_is_a_machine_setting() {
        let schema = speedwave_runtime::api::settings::machine_settings_schema();

        let known =
            crate::settings_path::ensure_known(&schema, "ui.features.experimental_harnesses");

        assert!(known.is_ok(), "{known:?}");
    }
}
