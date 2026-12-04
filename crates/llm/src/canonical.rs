//! Canonical JSON for everything that ends up in a prompt prefix (#120).
//!
//! Prompt prefix caching needs byte-identical requests. Without serde_json's `preserve_order`
//! feature every `serde_json::Map` is a `BTreeMap`, so keys come out sorted no matter how a value
//! was built. Cargo unifies features across the workspace, though: one dependency enabling
//! `preserve_order` turns every map into an `IndexMap`, and key order would then follow
//! insertion order (a `HashMap` source, a schema built in a different order, an agent's
//! arguments, …).
//!
//! These helpers sort explicitly at the outbound / persistence boundaries, so the bytes stay the
//! same with or without the feature. Without it, sorting is a no-op
//! ([`Value::sort_all_objects`] does nothing when maps are already sorted).

use serde::Serialize;
use serde_json::Value;

/// Sorts the keys of every object in `value`, recursively (arrays keep their order).
pub fn canonicalize(value: &mut Value) {
    value.sort_all_objects();
}

/// [`canonicalize`], by value.
#[must_use]
pub fn canonical(mut value: Value) -> Value {
    canonicalize(&mut value);
    value
}

/// Serializes `value` through a [`Value`] with every object's keys sorted, including the fields
/// of structs (unlike `serde_json::to_string`, which keeps their declaration order).
pub fn to_canonical_json_string<T: Serialize + ?Sized>(
    value: &T,
) -> Result<String, serde_json::Error> {
    serde_json::to_string(&canonical(serde_json::to_value(value)?))
}

/// `value` as JSON text with object keys sorted (for JSON that is sent as a string, such as
/// OpenAI's tool call `arguments`).
pub fn canonical_value_string(value: &Value) -> String {
    canonical(value.clone()).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, json};

    /// A value whose maps are built in reverse key order: with `preserve_order` that order
    /// survives until canonicalized.
    fn reversed() -> Value {
        let mut inner = Map::new();
        inner.insert("z".into(), json!(1));
        inner.insert("a".into(), json!([{"y": 1, "b": 2}]));
        let mut outer = Map::new();
        outer.insert("zeta".into(), Value::Object(inner));
        outer.insert("alpha".into(), json!(true));
        Value::Object(outer)
    }

    #[test]
    fn keys_are_sorted_at_every_level() {
        let expected = r#"{"alpha":true,"zeta":{"a":[{"b":2,"y":1}],"z":1}}"#;
        assert_eq!(canonical(reversed()).to_string(), expected);
        assert_eq!(canonical_value_string(&reversed()), expected);
        assert_eq!(to_canonical_json_string(&reversed()).unwrap(), expected);
    }

    #[test]
    fn struct_fields_are_sorted_too() {
        #[derive(Serialize)]
        struct S {
            zulu: u8,
            alpha: Value,
        }
        let s = S {
            zulu: 1,
            alpha: reversed(),
        };
        assert_eq!(
            to_canonical_json_string(&s).unwrap(),
            r#"{"alpha":{"alpha":true,"zeta":{"a":[{"b":2,"y":1}],"z":1}},"zulu":1}"#
        );
    }

    #[test]
    fn arrays_keep_their_order() {
        assert_eq!(canonical(json!([3, 1, 2])), json!([3, 1, 2]));
    }
}
