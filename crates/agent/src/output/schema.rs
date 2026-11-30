//! Structural outline of JSON: the shape of a large document in a few hundred tokens.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use serde_json::Value;

const MAX_DEPTH: usize = 6;
/// Distinct keys tracked per object (maps keyed by ids would otherwise grow without bound).
const MAX_KEYS: usize = 200;
const MAX_LISTED_KEYS: usize = 40;
const MAX_ENUM_VALUES: usize = 4;
const SHORT_STRING: usize = 40;

/// Merged shape of every value seen at one position.
#[derive(Default)]
struct Shape {
    seen: usize,
    nulls: usize,
    booleans: usize,
    numbers: usize,
    number_sample: Option<String>,
    strings: Strings,
    objects: usize,
    fields: BTreeMap<String, Shape>,
    more_keys: bool,
    arrays: usize,
    min_len: usize,
    max_len: usize,
    items: Option<Box<Shape>>,
}

#[derive(Default)]
struct Strings {
    count: usize,
    total: usize,
    max: usize,
    sample: Option<String>,
    values: BTreeSet<String>,
    many_values: bool,
}

impl Shape {
    fn add(&mut self, value: &Value, depth: usize) {
        self.seen += 1;
        match value {
            Value::Null => self.nulls += 1,
            Value::Bool(_) => self.booleans += 1,
            Value::Number(n) => {
                self.numbers += 1;
                self.number_sample.get_or_insert_with(|| n.to_string());
            }
            Value::String(s) => {
                let st = &mut self.strings;
                st.count += 1;
                st.total += s.len();
                st.max = st.max.max(s.len());
                st.sample.get_or_insert_with(|| clip(s));
                if s.len() > SHORT_STRING || st.values.len() > MAX_ENUM_VALUES {
                    st.many_values = true;
                } else {
                    st.values.insert(s.clone());
                }
            }
            Value::Object(map) => {
                self.objects += 1;
                if depth >= MAX_DEPTH {
                    return;
                }
                for (k, v) in map {
                    if !self.fields.contains_key(k) && self.fields.len() >= MAX_KEYS {
                        self.more_keys = true;
                        continue;
                    }
                    self.fields.entry(k.clone()).or_default().add(v, depth + 1);
                }
            }
            Value::Array(list) => {
                self.min_len = if self.arrays == 0 {
                    list.len()
                } else {
                    self.min_len.min(list.len())
                };
                self.max_len = self.max_len.max(list.len());
                self.arrays += 1;
                if depth >= MAX_DEPTH {
                    return;
                }
                let items = self.items.get_or_insert_default();
                for v in list {
                    items.add(v, depth + 1);
                }
            }
        }
    }

    /// One line describing the value; children are written by [`Shape::write`].
    fn summary(&self) -> String {
        let mut kinds = Vec::new();
        if self.objects > 0 {
            kinds.push("object".to_string());
        }
        if self.arrays > 0 {
            let len = if self.min_len == self.max_len {
                self.max_len.to_string()
            } else {
                format!("{}..{}", self.min_len, self.max_len)
            };
            let of = match &self.items {
                Some(items) if items.seen > 0 => format!(" of {}", items.summary()),
                _ => String::new(),
            };
            kinds.push(format!("array[{len}]{of}"));
        }
        if self.strings.count > 0 {
            kinds.push(self.strings.summary());
        }
        if self.numbers > 0 {
            let sample = self.number_sample.as_deref().unwrap_or_default();
            kinds.push(format!("number (e.g. {sample})"));
        }
        if self.booleans > 0 {
            kinds.push("boolean".to_string());
        }
        if self.nulls > 0 {
            kinds.push("null".to_string());
        }
        kinds.join(" | ")
    }

    /// The fields of the object here, or of the objects inside the arrays here.
    fn write(&self, out: &mut String, indent: usize, limit: usize) {
        if let Some(items) = &self.items {
            items.write(out, indent, limit);
        }
        let pad = "  ".repeat(indent);
        for (i, (key, field)) in self.fields.iter().enumerate() {
            if out.len() > limit {
                return;
            }
            if i == MAX_LISTED_KEYS {
                let left = self.fields.len() - i;
                let plus = if self.more_keys { "+" } else { "" };
                let _ = writeln!(out, "{pad}... {left}{plus} more keys");
                return;
            }
            let optional = if field.seen < self.objects { "?" } else { "" };
            let _ = writeln!(out, "{pad}.{key}{optional}: {}", field.summary());
            field.write(out, indent + 1, limit);
        }
    }
}

impl Strings {
    fn summary(&self) -> String {
        let avg = self.total / self.count;
        if !self.many_values && self.count > self.values.len() && self.values.len() > 1 {
            let values: Vec<String> = self.values.iter().map(|v| format!("{v:?}")).collect();
            format!("string ({})", values.join(" | "))
        } else if self.max > SHORT_STRING * 2 {
            format!("string (avg ~{}, max ~{})", size(avg), size(self.max))
        } else {
            let sample = self.sample.as_deref().unwrap_or_default();
            format!("string (e.g. {sample:?})")
        }
    }
}

fn size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    }
}

fn clip(s: &str) -> String {
    match s.char_indices().nth(SHORT_STRING) {
        Some((end, _)) => format!("{}...", &s[..end]),
        None => s.to_string(),
    }
}

/// Outline of `values` (merged as one position named `path`), at most about `max_bytes` long.
pub fn outline(values: &[&Value], path: &str, max_bytes: usize) -> String {
    let mut shape = Shape::default();
    for v in values {
        shape.add(v, 0);
    }
    let mut out = format!("{path}: {}\n", shape.summary());
    shape.write(&mut out, 1, max_bytes);
    if out.len() > max_bytes {
        let cut = super::floor_boundary(&out, max_bytes.saturating_sub(60));
        let cut = out[..cut].rfind('\n').map_or(cut, |i| i + 1);
        out.truncate(cut);
        out.push_str("... (outline truncated; drill down with schema_path)\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merges_array_elements_and_annotates_heavy_fields() {
        let doc = json!({
            "total_count": 3,
            "items": [
                { "id": 1, "state": "open", "body": "x".repeat(3000), "user": { "login": "a" } },
                { "id": 2, "state": "closed", "body": "y".repeat(1000), "labels": [] },
                { "id": 3, "state": "open", "body": null, "labels": [{ "name": "bug" }] },
            ]
        });
        let out = outline(&[&doc], "$", 4096);
        assert!(out.contains(".total_count: number (e.g. 3)"), "{out}");
        assert!(out.contains(".items: array[3] of object"), "{out}");
        assert!(
            out.contains(r#".state: string ("closed" | "open")"#),
            "{out}"
        );
        assert!(out.contains("max ~2.9 KB) | null"), "{out}");
        assert!(out.contains(".labels?: array[0..1] of object"), "{out}");
        assert!(out.contains(".user?: object"), "{out}");
        assert!(out.contains(".login: string"), "{out}");
    }

    #[test]
    fn stays_within_the_byte_limit() {
        let doc = Value::Object(
            (0..500)
                .map(|i| (format!("key_{i:04}"), json!({ "a": 1, "b": "two" })))
                .collect(),
        );
        let out = outline(&[&doc], "$", 600);
        assert!(out.len() <= 600, "{}", out.len());
        assert!(out.contains("outline truncated"));
    }
}
