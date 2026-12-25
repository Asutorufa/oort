//! What may not leave with something shared: credentials, and paths of this computer.
//!
//! Three things are looked for: the exact secrets and folders the host knows (configured API
//! keys, workspace roots), text that has the shape of a credential, and paths in places that say
//! something about the person or their projects. System locations (`/usr`, `/etc`, `/bin`,
//! `/dev`) are left alone: they are the same everywhere.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;

/// Stands in for a credential.
pub const REDACTED: &str = "<redacted>";
/// Stands in for a folder of this computer.
pub const REDACTED_PATH: &str = "<path>";

/// Shorter literals would match ordinary words.
const MIN_SECRET: usize = 8;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid built-in pattern")
}

static PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"-----BEGIN [A-Z ]*PRIVATE KEY(?: BLOCK)?-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY(?: BLOCK)?-----|\z)",
    )
});

/// Credentials that can be told by their form.
static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"\b(?:",
        r"gh[pousr]_[A-Za-z0-9]{30,}",
        r"|github_pat_[A-Za-z0-9_]{40,}",
        r"|glpat-[A-Za-z0-9_-]{20,}",
        r"|xox[abeoprs]-[A-Za-z0-9-]{10,}",
        r"|A(?:KIA|SIA)[0-9A-Z]{16}",
        r"|AIza[0-9A-Za-z_-]{35}",
        r"|ya29\.[0-9A-Za-z_-]{20,}",
        r"|npm_[A-Za-z0-9]{36}",
        r"|hf_[A-Za-z0-9]{30,}",
        r"|eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}",
        r")"
    ))
});

/// `sk-…`; also how some CSS classes start, so a digit is required.
static SK_KEY: LazyLock<Regex> = LazyLock::new(|| re(r"\b[sr]k[-_][A-Za-z0-9_-]{20,}"));

static BEARER: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\b(bearer|basic)(\s+)([A-Za-z0-9._~+/=-]{16,})"));

static URL_LOGIN: LazyLock<Regex> =
    LazyLock::new(|| re(r"([A-Za-z][A-Za-z0-9+.-]*://)[^\s/@:'\x22<>]*:[^\s/@'\x22<>]+@"));

/// `OPENAI_API_KEY=…`, as in an `.env` file or a shell line.
static ENV_ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"\b([A-Z][A-Z0-9_]*(?:KEY|TOKEN|SECRET|PASSWORD|PASSWD|CREDENTIALS?)|PASSWORD|TOKEN|SECRET)(\s*=\s*["']?)([^\s"'$<>]{4,})"#,
    )
});

/// `"api_key": "…"`, `password: …`; the value has to look like a literal.
static NAMED_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)\b((?:[a-z0-9]+[_-])*(?:api[_-]?key|access[_-]?key|secret|token|password|passwd))(["']?\s*[:=]\s*["']?)([A-Za-z0-9_+/=-]{16,})"#,
    )
});

/// The rest of a path. Stops at whatever ends a path in prose, code or JSON.
const REST: &str = r#"[^\s"'`<>|:;,(){}\[\]*?\x00-\x1f]*"#;

/// Paths that name a person or a project wherever they stand.
static PERSONAL_PATH: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r#"(^|[^A-Za-z0-9_./~-])((?:file://)?(?:/(?:home|Users|root|Volumes|mnt)/{REST}|/(?:private/)?var/folders/{REST}|/private/tmp/{REST}|[A-Za-z]:(?:\\+|/){REST}))"#
    ))
});

/// Further places files are kept. As URL paths they are common too (`/media/logo.png`), so they
/// are only taken for files where files are the subject: tool calls and their results.
static FILE_PATH: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(^|[^A-Za-z0-9_./~-])((?:file://)?/(?:tmp|var|opt|srv|media|data|workspaces?|app|private)/{REST})"
    ))
});

/// Something in the home folder of a person. Unlike [`PERSONAL_PATH`], `/home/about.html` is none:
/// in source it is more likely the address of a page.
static HOME_FILE: LazyLock<Regex> = LazyLock::new(|| {
    let name = r#"[^\s"'`<>|:;,(){}\[\]*?/\\\x00-\x1f]+"#;
    re(&format!(
        r#"(^|[^A-Za-z0-9_./~-])((?:file://)?(?:/(?:home|Users)/{name}/{REST}|/root/{REST}|[A-Za-z]:(?:\\+|/)Users(?:\\+|/){REST}))"#
    ))
});

#[derive(Debug, Clone, Default)]
pub struct Sanitizer {
    /// Longest first, so that one that contains another goes as a whole.
    secrets: Vec<String>,
    /// `(path, shown as)`, longest first.
    folders: Vec<(String, String)>,
    keep_paths: bool,
}

impl Sanitizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Leaves paths as they are (credentials still go).
    pub fn keep_paths(mut self, keep: bool) -> Self {
        self.keep_paths = keep;
        self
    }

    /// A credential to remove wherever it stands.
    pub fn secret(mut self, value: &str) -> Self {
        let value = value.trim();
        if value.len() >= MIN_SECRET && !self.secrets.iter().any(|s| s == value) {
            self.secrets.push(value.to_string());
            self.secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        }
        self
    }

    /// A folder of this computer and what to write instead of it (`<workspace>`).
    pub fn folder(mut self, path: &str, shown_as: &str) -> Self {
        let path = path.trim().trim_end_matches(['/', '\\']);
        // `/` or `C:` would match everything.
        if path.len() > 3 {
            self.folders.push((path.to_string(), shown_as.to_string()));
            if path.contains('\\') {
                // As it stands inside a JSON string.
                self.folders
                    .push((path.replace('\\', "\\\\"), shown_as.to_string()));
            }
            self.folders
                .sort_by_key(|(p, _)| std::cmp::Reverse(p.len()));
        }
        self
    }

    /// Prose: credentials, known folders and personal paths.
    pub fn text(&self, s: &str) -> String {
        let out = self.credentials(s, true);
        if self.keep_paths {
            return out;
        }
        hide_paths(&PERSONAL_PATH, &self.known_folders(&out))
    }

    /// Tool calls, their results and configuration: also paths that could be URLs elsewhere.
    pub fn strict(&self, s: &str) -> String {
        let out = self.text(s);
        if self.keep_paths {
            return out;
        }
        hide_paths(&FILE_PATH, &out)
    }

    /// Source that has to keep working (a canvas): only what is certain, the known folders, files
    /// in somebody's home folder and unmistakable credentials. What stands in for them has no
    /// angle brackets: `<path>` would be an element in HTML and SVG.
    pub fn source(&self, s: &str) -> String {
        let marks: Vec<&str> = [REDACTED, REDACTED_PATH]
            .into_iter()
            .chain(self.folders.iter().map(|(_, shown)| shown.as_str()))
            .collect();
        // What already reads like one of them (`<path>` in an SVG) is put aside meanwhile.
        let mut aside: Vec<(String, &str)> = Vec::new();
        let mut out = s.to_string();
        for (i, mark) in marks.iter().enumerate() {
            let slot = format!("\u{e000}{i}\u{e001}");
            out = out.replace(mark, &slot);
            aside.push((slot, mark));
        }
        out = self.known_folders(&self.credentials(&out, false));
        if !self.keep_paths {
            out = hide_paths(&HOME_FILE, &out);
        }
        for mark in &marks {
            out = out.replace(mark, mark.trim_matches(['<', '>']));
        }
        for (slot, mark) in aside {
            out = out.replace(&slot, mark);
        }
        out
    }

    /// Every string of a JSON value, as [`Self::strict`]; values under a name like `api_key` go
    /// whole.
    pub fn json(&self, v: &Value) -> Value {
        self.walk(v, &|s| self.strict(s))
    }

    /// The same for JSON that holds prose (a widget): strings as [`Self::text`].
    pub fn prose_json(&self, v: &Value) -> Value {
        self.walk(v, &|s| self.text(s))
    }

    fn walk(&self, v: &Value, clean: &dyn Fn(&str) -> String) -> Value {
        match v {
            Value::String(s) => Value::String(clean(s)),
            Value::Array(items) => items.iter().map(|v| self.walk(v, clean)).collect(),
            Value::Object(map) => map
                .iter()
                .map(|(k, v)| {
                    let v = match v {
                        Value::String(s) if is_secret_name(k) && !s.is_empty() => {
                            Value::String(REDACTED.into())
                        }
                        v => self.walk(v, clean),
                    };
                    (k.clone(), v)
                })
                .collect(),
            other => other.clone(),
        }
    }

    fn credentials(&self, s: &str, assignments: bool) -> String {
        let mut out = s.to_string();
        for secret in &self.secrets {
            if out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), REDACTED);
            }
        }
        out = PRIVATE_KEY.replace_all(&out, REDACTED).into_owned();
        out = TOKENS.replace_all(&out, REDACTED).into_owned();
        out = SK_KEY
            .replace_all(&out, |c: &Captures<'_>| {
                if c[0].bytes().any(|b| b.is_ascii_digit()) {
                    REDACTED.to_string()
                } else {
                    c[0].to_string()
                }
            })
            .into_owned();
        out = URL_LOGIN
            .replace_all(&out, format!("${{1}}{REDACTED}@"))
            .into_owned();
        if !assignments {
            return out;
        }
        out = BEARER
            .replace_all(&out, |c: &Captures<'_>| literal(c, &c[3]))
            .into_owned();
        out = ENV_ASSIGNMENT
            .replace_all(&out, format!("${{1}}${{2}}{REDACTED}"))
            .into_owned();
        NAMED_VALUE
            .replace_all(&out, |c: &Captures<'_>| literal(c, &c[3]))
            .into_owned()
    }

    fn known_folders(&self, s: &str) -> String {
        if self.keep_paths {
            return s.to_string();
        }
        let mut out = s.to_string();
        for (path, shown) in &self.folders {
            out = replace_folder(&out, path, shown);
        }
        out
    }
}

/// `prefix <redacted>`, if `value` mixes letters and digits like a generated one does.
fn literal(c: &Captures<'_>, value: &str) -> String {
    let digits = value.bytes().any(|b| b.is_ascii_digit());
    let letters = value.bytes().any(|b| b.is_ascii_alphabetic());
    if digits && letters {
        format!("{}{}{REDACTED}", &c[1], &c[2])
    } else {
        c[0].to_string()
    }
}

/// Replaces `folder` where a path component ends after it (`/a/b`, not `/a/bc`).
fn replace_folder(s: &str, folder: &str, shown: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find(folder) {
        let after = &rest[at + folder.len()..];
        out.push_str(&rest[..at]);
        let goes_on = after
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-'));
        out.push_str(if goes_on { folder } else { shown });
        rest = after;
    }
    out.push_str(rest);
    out
}

fn hide_paths(paths: &Regex, s: &str) -> String {
    paths
        .replace_all(s, |c: &Captures<'_>| {
            let path = c[2].trim_end_matches('.');
            let dots = &c[2][path.len()..];
            format!("{}{}{dots}", &c[1], hidden_path(path))
        })
        .into_owned()
}

/// `<path>/main.rs`: the file's own name stays, unless it could be the name of a person's folder.
fn hidden_path(path: &str) -> String {
    let parts: Vec<&str> = path
        .trim_start_matches("file://")
        .split(['/', '\\'])
        .filter(|p| !p.is_empty())
        .collect();
    match parts.last() {
        Some(name) if parts.len() > 3 && name.trim_start_matches('.').contains('.') => {
            format!("{REDACTED_PATH}/{name}")
        }
        _ => REDACTED_PATH.to_string(),
    }
}

/// Whether a field of this name holds a credential.
pub fn is_secret_name(name: &str) -> bool {
    let n: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    [
        "apikey",
        "accesskey",
        "secretkey",
        "privatekey",
        "secret",
        "token",
        "password",
        "passwd",
        "passphrase",
        "credential",
        "credentials",
        "authorization",
        "cookie",
    ]
    .iter()
    .any(|s| n.ends_with(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn s() -> Sanitizer {
        Sanitizer::new()
            .secret("hunter2-hunter2")
            .secret("short")
            .folder("/srv/projects/acme", "<workspace>")
    }

    #[test]
    fn credentials_go_wherever_they_stand() {
        for (text, clean) in [
            ("the key is hunter2-hunter2.", "the key is <redacted>."),
            ("sk-proj-abcDEF1234567890abcdef", "<redacted>"),
            (
                "token ghp_abcdefghijklmnopqrstuvwxyz0123456789",
                "token <redacted>",
            ),
            (
                "Authorization: Bearer abc.def-123456789012",
                "Authorization: Bearer <redacted>",
            ),
            ("postgres://bob:pa55@db/x", "postgres://<redacted>@db/x"),
            (
                "export DB_PASSWORD=letmein",
                "export DB_PASSWORD=<redacted>",
            ),
            (
                r#"{"api_key": "a1b2c3d4e5f6a7b8c9"}"#,
                r#"{"api_key": "<redacted>"}"#,
            ),
            (
                "-----BEGIN RSA PRIVATE KEY-----\nMII\n-----END RSA PRIVATE KEY-----\nok",
                "<redacted>\nok",
            ),
        ] {
            assert_eq!(s().text(text), clean);
        }
    }

    #[test]
    fn ordinary_text_stays() {
        for text in [
            "class=\"sk-cube-grid-animation-wrapper\"",
            "const token = parseTokenFromHeader(req)",
            "API_KEY=$OPENAI_KEY",
            "api_key = \"env:NAME\"",
            "see https://example.com/home/docs/a.html and /usr/bin/env, /etc/hosts",
            "GET /media/logo.png",
            "a short word",
            "and/or, 1/2, C: drive",
        ] {
            assert_eq!(s().text(text), text);
        }
    }

    #[test]
    fn paths_keep_only_the_file_name() {
        for (text, clean) in [
            ("/srv/projects/acme/src/a.rs:12", "<workspace>/src/a.rs:12"),
            ("/srv/projects/acme-old/x", "/srv/projects/acme-old/x"),
            ("open /home/alice/secret/plan.md.", "open <path>/plan.md."),
            ("cd /home/alice", "cd <path>"),
            ("/home/john.doe", "<path>"),
            ("/Users/bob.smith/", "<path>"),
            ("PATH=/home/a/bin:/home/b/bin", "PATH=<path>:<path>"),
            (r"C:\Users\bob\notes\a.txt", "<path>/a.txt"),
            (r"C:\\Users\\bob\\x", "<path>"),
            ("file:///home/a/b/c.html", "<path>/c.html"),
            ("(/root/.ssh/id_rsa)", "(<path>)"),
        ] {
            assert_eq!(s().text(text), clean);
        }
        assert_eq!(s().text("/tmp/x/y"), "/tmp/x/y");
        assert_eq!(s().strict("/tmp/run-1/log.txt"), "<path>");
        assert_eq!(s().strict("/srv/projects/acme-old/b.rs"), "<path>/b.rs");
        assert_eq!(
            s().keep_paths(true).strict("/home/alice/a hunter2-hunter2"),
            "/home/alice/a <redacted>"
        );
    }

    #[test]
    fn json_values_by_name_and_content() {
        let v = json!({
            "path": "/srv/projects/acme/a.rs",
            "headers": {"X-Auth-Token": "abc", "Accept": "text/html"},
            "max_tokens": 5,
            "list": ["/home/u/x/y.txt"]
        });
        assert_eq!(
            s().json(&v),
            json!({
                "path": "<workspace>/a.rs",
                "headers": {"X-Auth-Token": "<redacted>", "Accept": "text/html"},
                "max_tokens": 5,
                "list": ["<path>/y.txt"]
            })
        );
    }

    #[test]
    fn source_only_loses_what_is_certain() {
        let clean = |t: &str| s().source(t);
        assert_eq!(
            clean("<a href=\"/home/z.html\">/srv/projects/acme/a</a> password: abcdefgh12345678"),
            "<a href=\"/home/z.html\">workspace/a</a> password: abcdefgh12345678"
        );
        // Markup stays markup: nothing that is put in could open an element.
        assert_eq!(
            clean("<svg><path d=\"M0 0\"/><path>x</path><text>/home/ann/acme/plan.md</text></svg>"),
            "<svg><path d=\"M0 0\"/><path>x</path><text>path/plan.md</text></svg>"
        );
        assert_eq!(
            clean("fetch('C:\\\\Users\\\\ann\\\\x.csv') // /Users/ann/x"),
            "fetch('path/x.csv') // path"
        );
    }
}
