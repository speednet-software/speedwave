//! Macros exported for other crates.

use schemars::{JsonSchema, SchemaGenerator};
use speedwave_secure_channel::{checked_string, wire_enum};

wire_enum!(
    /// Test list.
    Colour {
        Red => "red",
        Green => "green",
    }
);

fn is_short(value: &str) -> bool {
    value.len() <= 3
}

checked_string!(
    /// Test string.
    Short,
    "short",
    "^.{0,3}$",
    max SHORT_MAX,
    is_short
);

const SHORT_MAX: usize = 3;

#[test]
fn a_closed_list_reads_only_its_spellings() {
    assert_eq!(Colour::ALL, [Colour::Red, Colour::Green]);
    assert_eq!(Colour::from_wire("green"), Some(Colour::Green));
    assert_eq!(Colour::from_wire("Green"), None);
    assert_eq!(Colour::Red.to_string(), "red");
    assert_eq!(
        serde_json::to_string(&Colour::Green).unwrap_or_default(),
        "\"green\""
    );
    assert!(serde_json::from_str::<Colour>("\"blue\"").is_err());
    assert!(serde_json::from_str::<Colour>("1").is_err());
}

#[test]
fn a_closed_list_has_a_named_enum_schema() {
    let mut generator = SchemaGenerator::default();
    assert_eq!(Colour::schema_name(), "Colour");
    assert_eq!(
        Colour::json_schema(&mut generator).to_value(),
        serde_json::json!({ "type": "string", "enum": ["red", "green"] })
    );
}

#[test]
fn a_checked_string_rejects_a_failing_value_and_names_the_kind() {
    assert_eq!(Short::new("abc").map(|v| v.to_string()), Ok("abc".into()));
    let error = Short::new("abcd")
        .err()
        .unwrap_or_else(|| panic!("rejected"));
    assert_eq!(error.kind(), "short");
    assert_eq!(error.to_string(), "invalid short");
    assert!(serde_json::from_str::<Short>("\"abcd\"").is_err());
    assert_eq!(
        serde_json::to_string(&Short::new("ab").unwrap_or_else(|_| panic!("valid")))
            .unwrap_or_default(),
        "\"ab\""
    );
}

#[test]
fn a_checked_string_schema_carries_the_pattern_and_the_limit() {
    let mut generator = SchemaGenerator::default();
    assert_eq!(
        Short::json_schema(&mut generator).to_value(),
        serde_json::json!({ "type": "string", "pattern": "^.{0,3}$", "maxLength": 3 })
    );
}
