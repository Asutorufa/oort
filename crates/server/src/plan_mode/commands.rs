//! Which `run_command` calls can only read: a short allowlist, anything unknown is refused.

use serde_json::Value;

/// Programs that write nothing, whatever their arguments (checked by [`reads_only`] otherwise).
const READERS: [&str; 22] = [
    "ls", "cat", "head", "tail", "wc", "pwd", "stat", "du", "df", "grep", "egrep", "fgrep", "cut",
    "nl", "basename", "dirname", "realpath", "readlink", "which", "echo", "true", "diff",
];

const GIT_READERS: [&str; 9] = [
    "status",
    "log",
    "diff",
    "show",
    "rev-parse",
    "ls-files",
    "ls-tree",
    "blame",
    "shortlog",
];

/// Whether the call's command only reads. It still needs the usual approval.
pub fn is_read_only(args: &Value) -> bool {
    let background = args.get("background").and_then(Value::as_bool) == Some(true);
    let Some(command) = args.get("command").and_then(Value::as_str) else {
        return false;
    };
    !background
        && segments(command).is_some_and(|s| !s.is_empty() && s.iter().all(|w| reads_only(w)))
}

fn reads_only(words: &[String]) -> bool {
    let Some((program, args)) = words.split_first() else {
        return false;
    };
    let none = |bad: &dyn Fn(&str) -> bool| !args.iter().any(|a| bad(a));
    match program.as_str() {
        "rg" => none(&|a| a.starts_with("--pre") || a.starts_with("--hostname-bin")),
        "find" => none(&|a| {
            ["-exec", "-ok", "-delete", "-fprint", "-fls"]
                .iter()
                .any(|f| a.starts_with(f))
        }),
        // Only `git <subcommand> …`: global options can run configured programs.
        "git" => {
            args.first()
                .is_some_and(|s| GIT_READERS.contains(&s.as_str()))
                // `--output`, `--ext-diff` and `--textconv`, also abbreviated.
                && none(&|a| {
                    ["--ou", "--ex", "--te"].iter().any(|f| a.starts_with(f))
                })
        }
        p => READERS.contains(&p),
    }
}

/// The words of each command of a pipeline (`|`, `&&`, `;`). `None` when the shell would do
/// anything else: substitutions, redirections, background jobs, escapes or grouping.
fn segments(command: &str) -> Option<Vec<Vec<String>>> {
    let mut out: Vec<Vec<String>> = vec![Vec::new()];
    let mut word: Option<String> = None;
    let mut chars = command.trim().chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                let w = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => w.push(c),
                    }
                }
            }
            '"' => {
                let w = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '$' | '`' | '\\' => return None,
                        c => w.push(c),
                    }
                }
            }
            '|' | ';' => {
                // `||` would hide a command behind a failing one; nothing readable needs it.
                if c == '|' && matches!(chars.peek(), Some('|' | '&')) {
                    return None;
                }
                out.last_mut()?.extend(word.take());
                out.push(Vec::new());
            }
            '&' => {
                if chars.next() != Some('&') {
                    return None;
                }
                out.last_mut()?.extend(word.take());
                out.push(Vec::new());
            }
            '\n' | '\r' | '$' | '`' | '\\' | '<' | '>' | '(' | ')' | '{' | '}' | '#' | '!' => {
                return None;
            }
            c if c.is_whitespace() => out.last_mut()?.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    out.last_mut()?.extend(word);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_known_readers_pass() {
        let ok = |c: &str| is_read_only(&json!({ "command": c }));
        for c in [
            "ls -la src",
            "git status --short",
            "git log --oneline | head -5",
            "rg \"foo|bar\" crates && wc -l Cargo.toml",
            "find . -name '*.rs'",
            "grep -rn 'a > b' .",
        ] {
            assert!(ok(c), "{c}");
        }
        for c in [
            "",
            "rm -rf x",
            "cat a > b",
            "cat a; rm b",
            "cat $(rm b)",
            "cat `rm b`",
            "cat \"$(rm b)\"",
            "ls & rm b",
            "ls || rm b",
            "ls |& tee b",
            "find . -delete",
            "find . \"-ex\"ec rm {} +",
            "git -c core.pager=x log",
            "git commit -m x",
            "git diff --output=x",
            "git diff --outp=x",
            "rg --pre ./x foo",
            "cat a\nrm b",
            "FOO=1 ls",
            "sort -o a b",
            "ls 'unterminated",
            r"cat a\; rm b",
        ] {
            assert!(!ok(c), "{c}");
        }
        assert!(!is_read_only(
            &json!({ "command": "ls", "background": true })
        ));
    }
}
