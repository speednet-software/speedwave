use std::collections::BTreeSet;

use serde_json::{Map, Value};

pub(super) struct Merged {
    pub(super) value: Value,
    pub(super) locked: BTreeSet<String>,
}

pub(super) fn merge(lower: &[&Value], managed: Option<&Value>) -> Merged {
    let mut value = Value::Object(Map::new());
    for layer in lower.iter().copied().chain(managed) {
        overlay(&mut value, layer);
    }
    let mut locked = BTreeSet::new();
    if let Some(managed) = managed {
        collect_leaf_paths(managed, "", &mut locked);
    }
    Merged { value, locked }
}

pub(super) fn changed_paths(before: &Value, after: &Value) -> Vec<String> {
    let mut changed = Vec::new();
    diff(before, after, "", &mut changed);
    changed
}

pub(super) fn restore_locked(edited: Value, user: &Value, managed: Option<&Value>) -> Value {
    let mut result = edited;
    if let Some(managed) = managed {
        restore_fields(&mut result, user, managed);
    }
    result
}

pub(super) fn first_overlap<'a>(path: &str, locked: &'a BTreeSet<String>) -> Option<&'a str> {
    locked
        .iter()
        .map(String::as_str)
        .find(|candidate| overlaps(path, candidate))
}

pub(super) fn without_nulls(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(_, child)| !child.is_null())
                .map(|(key, child)| (key.clone(), without_nulls(child)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn overlay(base: &mut Value, top: &Value) {
    match (base, top) {
        (_, Value::Null) => {}
        (Value::Object(base), Value::Object(top)) => {
            for (key, value) in top.iter().filter(|(_, value)| !value.is_null()) {
                overlay(base.entry(key).or_insert(Value::Null), value);
            }
        }
        (base, top) => *base = without_nulls(top),
    }
}

fn restore_fields(edited: &mut Value, user: &Value, managed: &Value) {
    let Value::Object(locked) = managed else {
        return;
    };
    let Some(edited_map) = edited.as_object_mut() else {
        return;
    };
    for (key, locked_child) in locked.iter().filter(|(_, child)| !is_unset(child)) {
        let user_child = user.get(key);
        let descend = locked_child.is_object() && edited_map.get(key).is_some_and(Value::is_object);
        if descend {
            if let Some(slot) = edited_map.get_mut(key) {
                restore_fields(slot, user_child.unwrap_or(&Value::Null), locked_child);
            }
        } else {
            match user_child {
                Some(original) => {
                    edited_map.insert(key.clone(), original.clone());
                }
                None => {
                    edited_map.remove(key);
                }
            }
        }
    }
}

fn is_unset(value: &Value) -> bool {
    value.is_null() || value.as_object().is_some_and(Map::is_empty)
}

fn collect_leaf_paths(value: &Value, path: &str, out: &mut BTreeSet<String>) {
    match value {
        Value::Null => {}
        Value::Object(map) => {
            for (key, child) in map {
                collect_leaf_paths(child, &join(path, key), out);
            }
        }
        _ => {
            out.insert(path.to_string());
        }
    }
}

fn diff(before: &Value, after: &Value, path: &str, changed: &mut Vec<String>) {
    let none = Map::new();
    match (fields(before, &none), fields(after, &none)) {
        (Some(before_fields), Some(after_fields)) => {
            let keys: BTreeSet<&String> = before_fields.keys().chain(after_fields.keys()).collect();
            for key in keys {
                diff(
                    before_fields.get(key).unwrap_or(&Value::Null),
                    after_fields.get(key).unwrap_or(&Value::Null),
                    &join(path, key),
                    changed,
                );
            }
        }
        _ if before != after => changed.push(path.to_string()),
        _ => {}
    }
}

fn fields<'a>(value: &'a Value, none: &'a Map<String, Value>) -> Option<&'a Map<String, Value>> {
    match value {
        Value::Object(map) => Some(map),
        Value::Null => Some(none),
        _ => None,
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn overlaps(a: &str, b: &str) -> bool {
    a == b || is_inside(a, b) || is_inside(b, a)
}

fn is_inside(child: &str, parent: &str) -> bool {
    child
        .strip_prefix(parent)
        .is_some_and(|rest| rest.starts_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn merged(lower: &[Value], managed: Option<Value>) -> Merged {
        let refs: Vec<&Value> = lower.iter().collect();
        merge(&refs, managed.as_ref())
    }

    fn locked(m: &Merged) -> Vec<&str> {
        m.locked.iter().map(String::as_str).collect()
    }

    #[test]
    fn a_higher_layer_overrides_a_scalar_of_a_lower_one() {
        let m = merged(&[json!({"a": 1, "b": 1}), json!({"a": 2})], None);
        assert_eq!(m.value, json!({"a": 2, "b": 1}));
        assert!(m.locked.is_empty());
    }

    #[test]
    fn objects_merge_key_by_key() {
        let m = merged(
            &[
                json!({"env": {"A": "1", "B": "1"}}),
                json!({"env": {"B": "2"}}),
            ],
            None,
        );
        assert_eq!(m.value, json!({"env": {"A": "1", "B": "2"}}));
    }

    #[test]
    fn null_does_not_override_a_value() {
        let m = merged(
            &[
                json!({"a": 1, "o": {"x": 1}}),
                json!({"a": null, "o": null}),
            ],
            None,
        );
        assert_eq!(m.value, json!({"a": 1, "o": {"x": 1}}));
    }

    #[test]
    fn nulls_do_not_reach_the_result() {
        let m = merged(&[json!({"a": null, "o": {"x": null, "y": 1}})], None);
        assert_eq!(m.value, json!({"o": {"y": 1}}));
    }

    #[test]
    fn a_list_of_a_higher_layer_replaces_the_whole_list() {
        let m = merged(&[json!({"l": [1, 2, 3]}), json!({"l": [9]})], None);
        assert_eq!(m.value, json!({"l": [9]}));
    }

    #[test]
    fn a_managed_field_overrides_the_user_and_is_locked() {
        let m = merged(
            &[json!({"t": {"endpoint": "user", "enabled": true}})],
            Some(json!({"t": {"endpoint": "org"}})),
        );
        assert_eq!(m.value, json!({"t": {"endpoint": "org", "enabled": true}}));
        assert_eq!(locked(&m), vec!["t.endpoint"]);
    }

    #[test]
    fn a_managed_list_replaces_the_users_list_and_locks_it_as_one_field() {
        let m = merged(
            &[json!({"p": {"policies": ["a", "b"]}})],
            Some(json!({"p": {"policies": ["c"]}})),
        );
        assert_eq!(m.value, json!({"p": {"policies": ["c"]}}));
        assert_eq!(locked(&m), vec!["p.policies"]);
    }

    #[test]
    fn a_managed_false_is_a_set_field() {
        let m = merged(&[json!({"flag": true})], Some(json!({"flag": false})));
        assert_eq!(m.value, json!({"flag": false}));
        assert_eq!(locked(&m), vec!["flag"]);
    }

    #[test]
    fn a_managed_null_and_an_empty_managed_object_lock_nothing() {
        let m = merged(
            &[json!({"a": 1, "o": {"x": 1}})],
            Some(json!({"a": null, "o": {}})),
        );
        assert_eq!(m.value, json!({"a": 1, "o": {"x": 1}}));
        assert!(m.locked.is_empty());
    }

    #[test]
    fn a_managed_map_key_locks_only_that_key() {
        let m = merged(
            &[json!({"env": {"A": "1", "B": "1"}})],
            Some(json!({"env": {"A": "org"}})),
        );
        assert_eq!(m.value, json!({"env": {"A": "org", "B": "1"}}));
        assert_eq!(locked(&m), vec!["env.A"]);
    }

    #[test]
    fn a_managed_object_over_a_scalar_replaces_it() {
        let m = merged(&[json!({"a": 1})], Some(json!({"a": {"b": 2}})));
        assert_eq!(m.value, json!({"a": {"b": 2}}));
        assert_eq!(locked(&m), vec!["a.b"]);
    }

    #[test]
    fn changed_paths_names_a_changed_scalar_an_added_and_a_removed_key() {
        let before = json!({"a": 1, "b": 1, "c": {"x": 1}});
        let after = json!({"a": 2, "c": {"x": 1}, "d": 1});
        assert_eq!(changed_paths(&before, &after), vec!["a", "b", "d"]);
    }

    #[test]
    fn changed_paths_sees_inside_an_object_that_appears_or_disappears() {
        let empty = json!({"claude": null});
        let filled = json!({"claude": {"env": {"B": "1"}}});
        assert_eq!(changed_paths(&empty, &filled), vec!["claude.env.B"]);
        assert_eq!(changed_paths(&filled, &empty), vec!["claude.env.B"]);
    }

    #[test]
    fn changed_paths_is_empty_for_equal_values() {
        let value = json!({"a": [1, 2], "o": {"x": null}});
        assert!(changed_paths(&value, &value.clone()).is_empty());
    }

    #[test]
    fn changed_paths_treats_a_changed_list_as_one_field() {
        let before = json!({"l": [1, 2]});
        let after = json!({"l": [1, 3]});
        assert_eq!(changed_paths(&before, &after), vec!["l"]);
    }

    fn set(paths: &[&str]) -> BTreeSet<String> {
        paths.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn a_path_overlaps_a_locked_path_that_is_equal_inside_or_around_it() {
        let locked = set(&["t.endpoint", "read_only"]);
        assert_eq!(first_overlap("t.endpoint", &locked), Some("t.endpoint"));
        assert_eq!(first_overlap("t", &locked), Some("t.endpoint"));
        assert_eq!(
            first_overlap("t.endpoint.host", &locked),
            Some("t.endpoint")
        );
        assert_eq!(first_overlap("read_only", &locked), Some("read_only"));
    }

    #[test]
    fn a_path_with_the_same_prefix_but_another_key_does_not_overlap() {
        let locked = set(&["t.endpoint"]);
        assert_eq!(first_overlap("t.endpoints", &locked), None);
        assert_eq!(first_overlap("tt", &locked), None);
        assert_eq!(first_overlap("t.enabled", &locked), None);
    }
}
