use schemars::generate::SchemaSettings;
use serde_json::{json, Map, Value};

use crate::body::{Body, TurnEvent};
use crate::consts::{
    MAX_ANSWER_BYTES, MAX_FRAME_BYTES, MAX_HANDSHAKE_FRAME_BYTES, MAX_MESSAGE_BYTES,
};
use crate::frame::{HandshakeEnvelope, InnerFrame, SealedEnvelope};
use crate::qr::QrPayload;

/// JSON Schema of protocol v1.
pub fn protocol_schema() -> Value {
    let settings = SchemaSettings::draft2020_12();
    let meta_schema = settings.meta_schema.clone();
    let mut generator = settings.into_generator();
    let bodies: Map<String, Value> = Body::schemas(&mut generator)
        .into_iter()
        .map(|(frame_type, schema)| (frame_type.as_str().to_string(), schema.to_value()))
        .collect();
    let variants = vec![
        generator.subschema_for::<HandshakeEnvelope>().to_value(),
        generator.subschema_for::<SealedEnvelope>().to_value(),
    ];
    generator.subschema_for::<InnerFrame>();
    generator.subschema_for::<QrPayload>();
    generator.subschema_for::<TurnEvent>();
    let mut root = json!({
        "$schema": meta_schema,
        "title": "Speedwave remote protocol v1 frame",
        "oneOf": variants,
        "$defs": generator.take_definitions(true),
    });
    let event_kinds = event_kinds(&root);
    if let Value::Object(object) = &mut root {
        object.insert("x-frame-bodies".into(), Value::Object(bodies));
        object.insert("x-event-kinds".into(), Value::Object(event_kinds));
        object.insert("x-byte-limits".into(), byte_limits());
    }
    require_every_property(&mut root);
    root
}

fn event_kinds(root: &Value) -> Map<String, Value> {
    root["$defs"]["TurnEvent"]["oneOf"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|variant| {
            variant["properties"]["kind"]["const"]
                .as_str()
                .map(|kind| (kind.to_string(), variant.clone()))
        })
        .collect()
}

fn byte_limits() -> Value {
    json!({
        "HandshakeEnvelope": MAX_HANDSHAKE_FRAME_BYTES,
        "SealedEnvelope": MAX_FRAME_BYTES,
        "MessageSendBody.text": MAX_MESSAGE_BYTES,
        "QueueSetBody.text": MAX_MESSAGE_BYTES,
        "QueuedText.text": MAX_MESSAGE_BYTES,
        "QuestionAnswerBody.answer": MAX_ANSWER_BYTES,
    })
}

fn require_every_property(value: &mut Value) {
    match value {
        Value::Object(object) => {
            if let Some(Value::Object(properties)) = object.get("properties") {
                let mut names: Vec<Value> = properties
                    .keys()
                    .map(|name| Value::String(name.clone()))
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
    use crate::codes::{EventKind, FrameType};

    fn walk<'a>(value: &'a Value, visit: &mut impl FnMut(&'a Map<String, Value>)) {
        match value {
            Value::Object(object) => {
                visit(object);
                object.values().for_each(|child| walk(child, visit));
            }
            Value::Array(items) => items.iter().for_each(|child| walk(child, visit)),
            _ => {}
        }
    }

    #[test]
    fn every_object_with_properties_is_closed_and_requires_every_key() {
        let schema = protocol_schema();
        let mut checked = 0;
        walk(&schema, &mut |object| {
            if let Some(Value::Object(properties)) = object.get("properties") {
                checked += 1;
                assert_eq!(
                    object.get("additionalProperties"),
                    Some(&Value::Bool(false))
                );
                let required: Vec<&str> = object["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                let mut names: Vec<&str> = properties.keys().map(String::as_str).collect();
                names.sort_unstable();
                assert_eq!(required, names);
            }
        });
        assert!(checked > 50);
        assert!(!schema.to_string().contains("\"additionalProperties\":true"));
    }

    #[test]
    fn the_root_is_a_one_of_the_two_envelopes_with_the_inner_frame_and_the_qr_payload_defined() {
        let schema = protocol_schema();
        assert_eq!(
            schema["$schema"],
            "https://json-schema.org/draft/2020-12/schema"
        );
        let refs: Vec<&str> = schema["oneOf"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|variant| variant["$ref"].as_str())
            .collect();
        assert_eq!(
            refs,
            ["#/$defs/HandshakeEnvelope", "#/$defs/SealedEnvelope"]
        );
        assert!(schema.get("anyOf").is_none());
        for name in [
            "InnerFrame",
            "QrPayload",
            "HandshakeEnvelope",
            "SealedEnvelope",
        ] {
            assert_eq!(
                schema["$defs"][name]["additionalProperties"],
                Value::Bool(false),
                "{name}"
            );
        }
    }

    #[test]
    fn the_schema_names_a_body_for_every_frame_type_and_a_shape_for_every_event_kind() {
        let schema = protocol_schema();
        for frame_type in FrameType::ALL {
            assert!(
                schema["x-frame-bodies"][frame_type.as_str()].is_object(),
                "{frame_type}"
            );
        }
        for kind in EventKind::ALL {
            assert_eq!(
                schema["x-event-kinds"][kind.as_str()]["properties"]["kind"]["const"],
                kind.as_str(),
                "{kind}"
            );
        }
        let kinds = schema["x-event-kinds"].as_object().map(Map::len);
        assert_eq!(kinds, Some(EventKind::ALL.len()));
    }

    #[test]
    fn the_envelope_types_list_the_frame_types_of_their_stage() {
        let schema = protocol_schema();
        let names = |value: &Value| -> Vec<String> {
            value["enum"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|name| name.as_str().map(str::to_string))
                .collect()
        };
        let handshake = names(&schema["$defs"]["HandshakeEnvelope"]["properties"]["type"]);
        let session = names(&schema["$defs"]["InnerFrame"]["properties"]["type"]);
        assert!(handshake.contains(&"client.hello".to_string()));
        assert!(handshake.contains(&"error".to_string()));
        assert!(handshake.contains(&"bye".to_string()));
        assert!(!handshake.contains(&"auth.ok".to_string()));
        assert!(session.contains(&"auth.ok".to_string()));
        assert!(session.contains(&"error".to_string()));
        assert!(!session.contains(&"client.hello".to_string()));
        assert_eq!(handshake.len() + session.len(), FrameType::ALL.len() + 2);
    }

    #[test]
    fn the_schema_carries_the_limits_the_types_enforce() {
        let schema = protocol_schema();
        let defs = &schema["$defs"];
        assert_eq!(
            defs["SealedEnvelope"]["properties"]["seq"]["maximum"],
            9_007_199_254_740_991u64
        );
        assert_eq!(defs["SealedEnvelope"]["properties"]["seq"]["minimum"], 0);
        assert_eq!(
            defs["HistoryPageBody"]["properties"]["limit"]["maximum"],
            30
        );
        assert_eq!(defs["HistoryPageBody"]["properties"]["limit"]["minimum"], 1);
        assert_eq!(defs["DeviceName"]["maxLength"], 64);
        assert_eq!(defs["QrPayload"]["properties"]["addrs"]["maxItems"], 8);
        assert_eq!(defs["QrPayload"]["properties"]["port"]["minimum"], 1);
        assert_eq!(schema["x-byte-limits"]["SealedEnvelope"], 4_194_304);
        assert_eq!(schema["x-byte-limits"]["HandshakeEnvelope"], 4096);
        assert_eq!(schema["x-byte-limits"]["MessageSendBody.text"], 1_000_000);
        assert_eq!(schema["x-byte-limits"]["QuestionAnswerBody.answer"], 12_288);
    }
}
