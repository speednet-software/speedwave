use crate::defaults::{resolve_model_alias, AnthropicModelInfo, ANTHROPIC_MODELS};

const FABLE_SLOGAN: &str = "Most capable for your hardest and longest-running tasks";

pub(super) fn picker_settings_arg(user_picker: Option<&serde_json::Value>) -> Option<String> {
    let fable = catalog_entry(&resolve_model_alias("fable"))?;
    let picker = match user_picker.and_then(serde_json::Value::as_object) {
        Some(own) if own.get("options").is_some_and(serde_json::Value::is_array) => own.clone(),
        _ => serde_json::Map::new(),
    };
    let replaces_built_in =
        picker.get("replaceBuiltInOptions") == Some(&serde_json::Value::Bool(true));
    let listed = picker
        .get("options")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|rows| {
            rows.iter().any(|row| {
                row.get("model")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    == Some(fable.id)
            })
        });
    if replaces_built_in || listed {
        None
    } else {
        with_fable(picker, fable)
    }
}

fn with_fable(
    mut picker: serde_json::Map<String, serde_json::Value>,
    fable: &AnthropicModelInfo,
) -> Option<String> {
    picker
        .entry("options")
        .or_insert_with(|| serde_json::json!([]))
        .as_array_mut()?
        .push(serde_json::json!({
            "model": fable.id,
            "label": fable.family,
            "description": format!("{} \u{b7} {FABLE_SLOGAN}", fable.family),
        }));
    let settings = serde_json::json!({ "modelPicker": picker });
    Some(ascii_json(&settings.to_string()))
}

fn ascii_json(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut units = [0u16; 2];
            for unit in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

fn catalog_entry(id: &str) -> Option<&'static AnthropicModelInfo> {
    ANTHROPIC_MODELS.iter().find(|m| m.id == id)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap/expect freely"
)]
mod tests {
    use super::*;

    #[test]
    fn picker_settings_offer_the_latest_catalog_fable_in_claude_codes_row_style() {
        let arg = picker_settings_arg(None).expect("the catalog has a latest Fable");
        let parsed: serde_json::Value = serde_json::from_str(&arg).expect("valid JSON");
        assert_eq!(
            parsed,
            serde_json::json!({
                "modelPicker": {
                    "options": [{
                        "model": "claude-fable-5-2",
                        "label": "Fable 5.2",
                        "description":
                            "Fable 5.2 \u{b7} Most capable for your hardest and longest-running tasks",
                    }],
                },
            })
        );
    }

    fn picker_options(arg: &str) -> Vec<serde_json::Value> {
        let parsed: serde_json::Value = serde_json::from_str(arg).expect("valid JSON");
        parsed["modelPicker"]["options"]
            .as_array()
            .expect("an options list")
            .clone()
    }

    #[test]
    fn picker_settings_keep_the_users_rows_and_flag_and_add_fable_after_them() {
        let own = serde_json::json!({
            "options": [{"model": "claude-opus-4-8", "label": "Opus 4.8"}],
            "replaceBuiltInOptions": false,
        });
        let arg = picker_settings_arg(Some(&own)).expect("the user does not list Fable 5.2");
        let parsed: serde_json::Value = serde_json::from_str(&arg).expect("valid JSON");
        assert_eq!(parsed["modelPicker"]["replaceBuiltInOptions"], false);
        let options = picker_options(&arg);
        let models: Vec<&str> = options
            .iter()
            .map(|row| row["model"].as_str().expect("a model"))
            .collect();
        assert_eq!(models, ["claude-opus-4-8", "claude-fable-5-2"]);
    }

    #[test]
    fn picker_settings_leave_the_user_in_charge_when_they_list_the_model_already() {
        let own = serde_json::json!({
            "options": [{"model": " claude-fable-5-2 ", "label": "My Fable"}],
        });
        assert_eq!(picker_settings_arg(Some(&own)), None);
    }

    #[test]
    fn picker_settings_leave_a_user_list_that_replaces_the_built_in_rows_alone() {
        let own = serde_json::json!({
            "options": [{"model": "claude-sonnet-5-5"}],
            "replaceBuiltInOptions": true,
        });
        assert_eq!(picker_settings_arg(Some(&own)), None);
    }

    #[test]
    fn picker_settings_replace_a_user_value_claude_code_could_not_read() {
        let ours: serde_json::Value =
            serde_json::from_str(&picker_settings_arg(None).unwrap()).unwrap();
        for own in [
            serde_json::json!("claude-fable-5-2"),
            serde_json::json!({"options": "claude-fable-5-2"}),
            serde_json::json!({"replaceBuiltInOptions": true}),
        ] {
            let arg = picker_settings_arg(Some(&own)).expect("ours replaces it");
            let parsed: serde_json::Value = serde_json::from_str(&arg).expect("valid JSON");
            assert_eq!(parsed, ours, "{own}");
        }
    }

    #[test]
    fn picker_settings_cross_the_exec_transport_as_ascii() {
        let arg = picker_settings_arg(None).expect("the catalog has a latest Fable");
        assert!(arg.is_ascii(), "{arg}");
        assert!(arg.contains("\\u00b7"), "{arg}");
    }

    #[test]
    fn ascii_json_escapes_characters_outside_the_basic_plane_as_surrogate_pairs() {
        let escaped = ascii_json(r#"{"label":"a·😀"}"#);
        assert_eq!(escaped, r#"{"label":"a\u00b7\ud83d\ude00"}"#);
        let parsed: serde_json::Value = serde_json::from_str(&escaped).expect("valid JSON");
        assert_eq!(parsed["label"], "a·😀");
    }
}
