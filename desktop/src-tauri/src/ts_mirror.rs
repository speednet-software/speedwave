use std::collections::BTreeMap;

use serde::Serialize;

#[expect(
    clippy::expect_used,
    reason = "test support: an unreadable interface is a broken TS source"
)]
pub(crate) fn ts_interface_fields(src: &'static str, name: &str) -> Vec<&'static str> {
    let start = interface_body_start(src, name).unwrap_or_else(|| {
        panic!("the TS source must declare `export interface {name} {{` or `interface {name} {{`")
    });
    let body = src[start..]
        .split("\n}")
        .next()
        .expect("interface must be closed");
    let mut fields: Vec<&str> = body
        .lines()
        .filter_map(|l| l.split(':').next())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('/') && !s.starts_with('*'))
        .collect();
    fields.sort_unstable();
    fields
}

fn interface_body_start(src: &str, name: &str) -> Option<usize> {
    ["export interface", "interface"]
        .iter()
        .find_map(|keyword| {
            let marker = format!("{keyword} {name} {{");
            src.match_indices(&marker)
                .find(|(at, _)| *at == 0 || src.as_bytes()[*at - 1] == b'\n')
                .map(|(at, _)| at + marker.len())
        })
}

#[expect(
    clippy::expect_used,
    reason = "test support: a sample that is not a JSON object is a broken fixture"
)]
pub(crate) fn rust_fields<T: Serialize>(sample: &T) -> Vec<String> {
    let json = serde_json::to_value(sample).expect("sample serializes");
    let mut keys: Vec<String> = json
        .as_object()
        .expect("sample is an object")
        .keys()
        .cloned()
        .collect();
    keys.sort_unstable();
    keys
}

pub(crate) fn ts_union_members(src: &'static str, name: &str) -> Vec<&'static str> {
    let marker = format!("export type {name} =");
    let idx = src
        .find(&marker)
        .unwrap_or_else(|| panic!("the TS source must declare `{marker}`"));
    let mut members: Vec<&str> = src[idx + marker.len()..]
        .split(';')
        .next()
        .unwrap_or("")
        .split('|')
        .map(|member| member.trim().trim_matches('\''))
        .filter(|member| !member.is_empty())
        .collect();
    members.sort_unstable();
    members
}

#[expect(
    clippy::expect_used,
    reason = "test support: a unit variant that does not serialize to a string is a broken fixture"
)]
pub(crate) fn serde_names<T: Serialize>(values: &[T]) -> Vec<String> {
    let mut names: Vec<String> = values
        .iter()
        .map(|value| {
            serde_json::to_value(value)
                .expect("value serializes")
                .as_str()
                .expect("a unit variant serializes to a string")
                .to_string()
        })
        .collect();
    names.sort_unstable();
    names
}

pub(crate) struct TsTaggedUnion {
    pub(crate) inline: BTreeMap<String, Vec<String>>,
    pub(crate) named: Vec<String>,
}

pub(crate) fn ts_tagged_union(src: &'static str, name: &str) -> TsTaggedUnion {
    let marker = format!("export type {name} =");
    let idx = src
        .find(&marker)
        .unwrap_or_else(|| panic!("the TS source must declare `{marker}`"));
    let body = src[idx + marker.len()..]
        .split(";\n\n")
        .next()
        .unwrap_or("");
    let mut union = TsTaggedUnion {
        inline: BTreeMap::new(),
        named: Vec::new(),
    };
    for member in body.lines().filter_map(|l| l.trim().strip_prefix('|')) {
        let member = member.trim().trim_end_matches(';').trim();
        let Some(inner) = member
            .strip_prefix('{')
            .and_then(|rest| rest.strip_suffix('}'))
        else {
            union.named.push(member.to_string());
            continue;
        };
        let mut tag = None;
        let mut fields: Vec<String> = Vec::new();
        for field in inner.split(';').map(str::trim).filter(|f| !f.is_empty()) {
            let (key, value) = field
                .split_once(':')
                .unwrap_or_else(|| panic!("a union field must read `key: type`, got `{field}`"));
            if key.trim() == "type" {
                tag = Some(value.trim().trim_matches('\'').to_string());
            }
            fields.push(key.trim().to_string());
        }
        fields.sort_unstable();
        let tag =
            tag.unwrap_or_else(|| panic!("a union member must carry a `type` tag: `{member}`"));
        union.inline.insert(tag, fields);
    }
    union
}

#[cfg(test)]
mod tests {
    use super::ts_interface_fields;

    const SRC: &str = "export interface Shown {\n  b: string;\n  a: number;\n}\n\ninterface Hidden {\n  y: string;\n  x?: number;\n}\n";

    #[test]
    fn an_exported_interface_is_found() {
        assert_eq!(ts_interface_fields(SRC, "Shown"), vec!["a", "b"]);
    }

    #[test]
    fn a_non_exported_interface_is_found() {
        assert_eq!(ts_interface_fields(SRC, "Hidden"), vec!["x?", "y"]);
    }

    #[test]
    fn a_mention_inside_a_line_is_skipped_for_the_declaration() {
        assert_eq!(
            ts_interface_fields(
                "// see interface Foo {\ninterface Foo {\n  a: string;\n}\n",
                "Foo"
            ),
            vec!["a"]
        );
    }

    #[test]
    #[should_panic(expected = "the TS source must declare")]
    fn a_missing_interface_panics() {
        ts_interface_fields(SRC, "Absent");
    }

    #[test]
    #[should_panic(expected = "the TS source must declare")]
    fn an_indented_interface_is_not_a_declaration() {
        ts_interface_fields("  interface Nested {\n  a: string;\n}\n", "Nested");
    }
}
