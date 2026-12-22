//! Text replacements of an `edit_file` call: read from its arguments and applied in memory, so
//! a file is only written once every one of them is known to match.

use oort_agent::ToolError;
use serde_json::Value;

use crate::builtin::str_arg;
use crate::builtin::workspace::{replace_all, replace_exact};

/// One exact replacement in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextEdit<'a> {
    pub old_text: &'a str,
    pub new_text: &'a str,
    /// Replace every occurrence instead of requiring a unique match.
    pub replace_all: bool,
}

fn invalid(m: impl Into<String>) -> ToolError {
    ToolError::InvalidArguments(m.into())
}

fn message(e: ToolError) -> String {
    match e {
        ToolError::InvalidArguments(m) => m,
        e => e.to_string(),
    }
}

impl<'a> TextEdit<'a> {
    fn from_value(v: &'a Value) -> Result<Self, ToolError> {
        Ok(Self {
            old_text: str_arg(v, "old_text")?,
            new_text: str_arg(v, "new_text")?,
            replace_all: replace_all(v),
        })
    }

    /// The `edits` of an `edit_file` call.
    pub(crate) fn from_args(args: &'a Value) -> Result<Vec<Self>, ToolError> {
        // Spelled out for sessions whose frozen catalog still has the single-edit arguments.
        let edits = args.get("edits").and_then(Value::as_array).ok_or_else(|| {
            invalid("pass `edits`: an array of { old_text, new_text, replace_all? }")
        })?;
        if edits.is_empty() {
            return Err(invalid("`edits` must not be empty"));
        }
        edits
            .iter()
            .enumerate()
            .map(|(i, e)| {
                Self::from_value(e).map_err(|e| invalid(format!("edit {}: {}", i + 1, message(e))))
            })
            .collect()
    }
}

/// `old` with `edits` applied in order, each to the result of the ones before it. Fails with
/// every edit that does not apply, numbered from 1 when there are several.
fn apply_edits(rel: &str, old: &str, edits: &[TextEdit<'_>]) -> Result<String, ToolError> {
    let mut text = old.to_string();
    let mut errors = Vec::new();
    for (i, e) in edits.iter().enumerate() {
        let result = replace_exact(
            &text,
            e.old_text,
            e.new_text,
            e.replace_all,
            rel,
            "old_text",
        )
        .and_then(|next| {
            if next == text {
                Err(invalid("old_text and new_text are identical"))
            } else {
                Ok(next)
            }
        });
        match result {
            Ok(next) => text = next,
            Err(e) if edits.len() == 1 => return Err(e),
            Err(e) => errors.push(format!("edit {}: {}", i + 1, message(e))),
        }
    }
    if !errors.is_empty() {
        return Err(invalid(format!(
            "no edits were applied; {}",
            errors.join("; ")
        )));
    }
    if text == old {
        return Err(invalid("the edits leave the file unchanged"));
    }
    Ok(text)
}

/// `(old, new)` text of an `edit_file` call on a file's bytes.
pub(crate) fn compute_edit(
    rel: &str,
    bytes: Vec<u8>,
    edits: &[TextEdit<'_>],
) -> Result<(String, String), ToolError> {
    let failed = |m: &str| ToolError::Failed(format!("{rel}: {m}"));
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return Err(failed("is a binary file"));
    }
    let old = String::from_utf8(bytes).map_err(|_| failed("is not UTF-8 text"))?;
    let new = apply_edits(rel, &old, edits)?;
    Ok((old, new))
}
