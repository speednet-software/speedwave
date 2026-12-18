use schemars::generate::SchemaSettings;
use serde_json::{Map, Value};

use crate::body::Body;
use crate::frame::Envelope;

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
            if let Some(Value::Object(properties)) = object.get("properties") {
                let mut names: Vec<Value> = properties.keys().cloned().map(Value::String).collect();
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
        assert_eq!(defs["JpegImage"]["pattern"], "^_9j_[A-Za-z0-9_-]*$");
        assert_eq!(defs["PageUrl"]["maxLength"], 2048);
        assert_eq!(defs["LinkRef"]["pattern"], "^e[1-9][0-9]{0,15}$");
        assert_eq!(defs["Site"]["maxLength"], 300);
        assert_eq!(defs["SitesPolicy"]["properties"]["rules"]["maxItems"], 100);
    }

    #[test]
    fn the_schema_carries_the_act_limits_the_types_enforce() {
        let schema = protocol_schema();
        let defs = &schema["$defs"];
        let ttl = &defs["OpPrepareBody"]["properties"]["ttl_ms"];
        assert_eq!(
            (&ttl["minimum"], &ttl["maximum"]),
            (&1.into(), &600_000.into())
        );
        let clicks = &defs["ClickArgs"]["properties"]["click_count"];
        assert_eq!(
            (&clicks["minimum"], &clicks["maximum"]),
            (&1.into(), &2.into())
        );
        assert_eq!(defs["TypeArgs"]["properties"]["text"]["maxLength"], 65_536);
        let values = &defs["SelectArgs"]["properties"]["values"];
        assert_eq!(
            (&values["maxItems"], &values["items"]["maxLength"]),
            (&100.into(), &512.into())
        );
        assert_eq!(defs["WaitArgs"]["properties"]["ms"]["maximum"], 60_000);
        assert_eq!(defs["WaitArgs"]["properties"]["text"]["maxLength"], 512);
        assert_eq!(defs["UploadArgs"]["properties"]["files"]["maxItems"], 10);
        assert_eq!(defs["UploadFile"]["properties"]["path"]["maxLength"], 4096);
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
                "close_tab"
            ]
        );
    }
}
