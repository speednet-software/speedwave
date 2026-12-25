use schemars::generate::SchemaSettings;
use serde_json::{Map, Value};

use crate::body::Body;
use crate::frame::Envelope;

const OPTIONAL_KEY: &str = "x-optional";

/// JSON Schema of protocol v1.
pub fn protocol_schema() -> Value {
    let mut generator = SchemaSettings::draft2020_12().into_generator();
    let bodies: Map<String, Value> = Body::schemas(&mut generator)
        .into_iter()
        .map(|(frame_type, schema)| (frame_type.as_str().to_string(), schema.to_value()))
        .collect();
    let mut root = generator.root_schema_for::<Envelope>().to_value();
    if let Value::Object(object) = &mut root {
        object.insert("title".into(), "Speedwave browser protocol v1 frame".into());
        object.insert("x-frame-bodies".into(), Value::Object(bodies));
    }
    require_every_property(&mut root);
    root
}

fn require_every_property(value: &mut Value) {
    match value {
        Value::Object(object) => {
            if let Some(Value::Object(properties)) = object.get_mut("properties") {
                let mut names: Vec<Value> = properties
                    .iter_mut()
                    .filter_map(|(name, property)| {
                        let optional = property
                            .as_object_mut()
                            .and_then(|p| p.remove(OPTIONAL_KEY))
                            .is_some();
                        (!optional).then(|| Value::String(name.clone()))
                    })
                    .collect();
                names.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
                object.insert("required".into(), Value::Array(names));
            }
            for child in object.values_mut() {
                require_every_property(child);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(require_every_property),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codes::FrameType;
    use crate::consts::{
        MAX_ACTION_TEXT_CHARS, MAX_CHORD_REPEAT, MAX_HOST_PATH_CHARS, MAX_OPTIONS,
        MAX_OPTION_CHARS, MAX_PAGE_PATTERN_CHARS, MAX_PREPARE_TTL_MS, MAX_SESSION_SENSITIVE_PAGES,
        MAX_UPLOAD_BYTES, MAX_UPLOAD_FILES, MAX_WAIT_MS, MAX_WAIT_TEXT_CHARS,
    };

    #[test]
    fn the_schema_closes_every_object_and_requires_every_key() {
        let schema = protocol_schema();
        let text = schema.to_string();
        assert!(!text.contains("\"additionalProperties\":true"));
        let required = schema["required"].as_array().map(Vec::len);
        assert_eq!(required, Some(8));
        assert_eq!(schema["additionalProperties"], Value::Bool(false));
        for frame_type in FrameType::ALL {
            assert!(
                schema["x-frame-bodies"][frame_type.as_str()].is_object(),
                "{frame_type}"
            );
        }
    }

    #[test]
    fn a_key_left_out_when_empty_is_not_required_and_a_stage_one_read_validates() {
        let schema = protocol_schema();
        let page = &schema["$defs"]["ReadPageOutput"];
        let required: Vec<&str> = page["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(
            required,
            ["cursor", "origin", "skipped_frames", "tab", "text"]
        );
        assert!(page["properties"]["frame_origins"].is_object());
        assert!(!schema.to_string().contains(OPTIONAL_KEY));
        let stage_one = serde_json::json!({
            "tab": "t1", "origin": "https://example.com", "text": "x", "cursor": null, "skipped_frames": []
        });
        assert!(required.iter().all(|key| stage_one.get(key).is_some()));
    }

    #[test]
    fn the_schema_carries_the_length_limits_the_types_enforce() {
        let schema = protocol_schema();
        let defs = &schema["$defs"];
        assert_eq!(defs["Origin"]["maxLength"], 300);
        assert_eq!(
            defs["HostHelloBody"]["properties"]["origin"]["maxLength"],
            256
        );
        assert_eq!(
            defs["PairRevealBody"]["properties"]["label"]["maxLength"],
            64
        );
        assert_eq!(defs["TabInfo"]["properties"]["title"]["maxLength"], 512);
        assert_eq!(defs["EventBody"]["properties"]["title"]["maxLength"], 512);
        let page = &defs["ReadPageOutput"]["properties"];
        assert_eq!(page["text"]["maxLength"], 48_000);
        assert_eq!(page["skipped_frames"]["maxItems"], 64);
        assert_eq!(page["frame_origins"]["maxItems"], 64);
        assert_eq!(defs["JpegImage"]["pattern"], "^_9j_[A-Za-z0-9_-]*$");
        assert_eq!(defs["PageUrl"]["maxLength"], 2048);
        assert_eq!(defs["LinkRef"]["pattern"], "^e[1-9][0-9]{0,15}$");
        assert_eq!(defs["Site"]["maxLength"], 300);
        assert_eq!(defs["SitesPolicy"]["properties"]["rules"]["maxItems"], 100);
        assert_eq!(defs["PagePattern"]["maxLength"], MAX_PAGE_PATTERN_CHARS);
        assert_eq!(
            defs["SessionPagesBody"]["properties"]["sensitive_pages"]["maxItems"],
            MAX_SESSION_SENSITIVE_PAGES
        );
    }

    #[test]
    fn the_schema_carries_the_act_limits_the_types_enforce() {
        let schema = protocol_schema();
        let defs = &schema["$defs"];
        let ttl = &defs["OpPrepareBody"]["properties"]["ttl_ms"];
        assert_eq!(
            (&ttl["minimum"], &ttl["maximum"]),
            (&1.into(), &MAX_PREPARE_TTL_MS.into())
        );
        let clicks = &defs["ClickArgs"]["properties"]["click_count"];
        assert_eq!(
            (&clicks["minimum"], &clicks["maximum"]),
            (&1.into(), &2.into())
        );
        assert_eq!(
            defs["TypeArgs"]["properties"]["text"]["maxLength"],
            MAX_ACTION_TEXT_CHARS
        );
        let values = &defs["SelectArgs"]["properties"]["values"];
        assert_eq!(
            (&values["maxItems"], &values["items"]["maxLength"]),
            (&MAX_OPTIONS.into(), &MAX_OPTION_CHARS.into())
        );
        assert_eq!(defs["WaitArgs"]["properties"]["ms"]["maximum"], MAX_WAIT_MS);
        assert_eq!(
            defs["WaitArgs"]["properties"]["text"]["maxLength"],
            MAX_WAIT_TEXT_CHARS
        );
        assert_eq!(
            defs["UploadArgs"]["properties"]["files"]["maxItems"],
            MAX_UPLOAD_FILES
        );
        let file = &defs["UploadFile"]["properties"];
        assert_eq!(file["path"]["maxLength"], MAX_HOST_PATH_CHARS);
        assert_eq!(file["bytes"]["maximum"], MAX_UPLOAD_BYTES);
        let selected = &defs["ActionOutput"]["properties"]["selected"];
        assert_eq!(
            (&selected["maxItems"], &selected["items"]["maxLength"]),
            (&MAX_OPTIONS.into(), &MAX_OPTION_CHARS.into())
        );
        let variants: Vec<&str> = defs["ActionArgs"]["oneOf"]
            .as_array()
            .map(|all| {
                all.iter()
                    .filter_map(|v| v["required"][0].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            variants,
            [
                "click",
                "type",
                "select",
                "press_key",
                "hover",
                "wait",
                "dialog_respond",
                "upload",
                "navigate",
                "close_tab",
                "click_point",
                "type_focus",
                "press_chord"
            ]
        );
        let point = &defs["ClickPointArgs"]["properties"];
        assert_eq!(point["modifiers"]["maxItems"], 1);
        assert_eq!(
            (
                &point["coordinate"]["minItems"],
                &point["coordinate"]["maxItems"]
            ),
            (&2.into(), &2.into())
        );
        assert_eq!(point["coordinate"]["items"]["maximum"], u16::MAX);
        let repeat = &defs["PressChordArgs"]["properties"]["repeat"];
        assert_eq!(
            (&repeat["minimum"], &repeat["maximum"]),
            (&1.into(), &MAX_CHORD_REPEAT.into())
        );
        assert_eq!(defs["TypeFocusArgs"]["properties"]["text"]["minLength"], 1);
    }
}
