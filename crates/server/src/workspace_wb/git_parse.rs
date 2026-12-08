//! Pure Git output parsers (`git status --porcelain=v2 --branch` and unified diff hunks).

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct GitStatusEntry {
    pub path: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orig_path: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct GitStatusParsed {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub head_sha: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub staged: Vec<GitStatusEntry>,
    pub unstaged: Vec<GitStatusEntry>,
    pub untracked: Vec<GitStatusEntry>,
}

pub(super) fn parse_porcelain_v2(raw: &str) -> GitStatusParsed {
    let mut out = GitStatusParsed::default();
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("# branch.head ") {
            let b = rest.trim();
            if !b.is_empty() && b != "(detached)" {
                out.branch = Some(b.to_string());
            } else if b == "(detached)" {
                out.branch = Some("HEAD (detached)".to_string());
            }
        } else if let Some(rest) = line.strip_prefix("# branch.oid ") {
            let oid = rest.trim();
            if oid != "(initial)" && !oid.is_empty() {
                out.head_sha = Some(oid.chars().take(7).collect());
            }
        } else if let Some(rest) = line.strip_prefix("# branch.upstream ") {
            let up = rest.trim();
            if !up.is_empty() {
                out.upstream = Some(up.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
            for tok in rest.split_whitespace() {
                if let Some(n) = tok.strip_prefix('+') {
                    out.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = tok.strip_prefix('-') {
                    out.behind = n.parse().unwrap_or(0);
                }
            }
        } else if let Some(rest) = line.strip_prefix("1 ") {
            let parts: Vec<&str> = rest.splitn(8, ' ').collect();
            if parts.len() == 8 {
                let xy = parts[0].as_bytes();
                let path = parts[7].to_string();
                if xy.len() == 2 {
                    let x = xy[0] as char;
                    let y = xy[1] as char;
                    if x != '.' {
                        out.staged.push(GitStatusEntry {
                            path: path.clone(),
                            status: x.to_string(),
                            orig_path: None,
                        });
                    }
                    if y != '.' {
                        out.unstaged.push(GitStatusEntry {
                            path,
                            status: y.to_string(),
                            orig_path: None,
                        });
                    }
                }
            }
        } else if let Some(rest) = line.strip_prefix("2 ") {
            let parts: Vec<&str> = rest.splitn(9, ' ').collect();
            if parts.len() == 9 {
                let xy = parts[0].as_bytes();
                let mut paths = parts[8].splitn(2, '\t');
                let path = paths.next().unwrap_or_default().to_string();
                let orig_path = paths.next().map(ToString::to_string);
                if xy.len() == 2 {
                    let x = xy[0] as char;
                    let y = xy[1] as char;
                    if x != '.' {
                        out.staged.push(GitStatusEntry {
                            path: path.clone(),
                            status: x.to_string(),
                            orig_path: orig_path.clone(),
                        });
                    }
                    if y != '.' {
                        out.unstaged.push(GitStatusEntry {
                            path,
                            status: y.to_string(),
                            orig_path,
                        });
                    }
                }
            }
        } else if let Some(rest) = line.strip_prefix("u ") {
            let parts: Vec<&str> = rest.splitn(10, ' ').collect();
            if parts.len() == 10 {
                out.unstaged.push(GitStatusEntry {
                    path: parts[9].to_string(),
                    status: "U".to_string(),
                    orig_path: None,
                });
            }
        } else if let Some(rest) = line.strip_prefix("? ") {
            out.untracked.push(GitStatusEntry {
                path: rest.to_string(),
                status: "U".to_string(),
                orig_path: None,
            });
        }
    }
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct DiffLine {
    /// `"context"`, `"add"`, or `"del"`.
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_line: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiffHunk {
    pub index: usize,
    pub header: String,
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    /// Self-contained unified patch for `git apply` on this single hunk.
    pub patch: String,
    pub lines: Vec<DiffLine>,
}

struct HunkBuilder<'a> {
    header: String,
    old_start: usize,
    old_count: usize,
    new_start: usize,
    new_count: usize,
    raw_lines: Vec<&'a str>,
    lines: Vec<DiffLine>,
}

impl HunkBuilder<'_> {
    fn finish(self, index: usize, header_lines: &[&str]) -> DiffHunk {
        let mut patch = String::new();
        for h in header_lines {
            patch.push_str(h);
            patch.push('\n');
        }
        patch.push_str(&self.header);
        patch.push('\n');
        for l in self.raw_lines {
            patch.push_str(l);
            patch.push('\n');
        }
        DiffHunk {
            index,
            header: self.header,
            old_start: self.old_start,
            old_count: self.old_count,
            new_start: self.new_start,
            new_count: self.new_count,
            patch,
            lines: self.lines,
        }
    }
}

fn parse_hunk_range(token: &str) -> (usize, usize) {
    let trimmed = token.trim_start_matches(['-', '+']);
    if let Some((a, b)) = trimmed.split_once(',') {
        (a.parse().unwrap_or(0), b.parse().unwrap_or(0))
    } else {
        (trimmed.parse().unwrap_or(0), 1)
    }
}

pub(super) fn parse_diff_hunks(raw_diff: &str) -> Vec<DiffHunk> {
    let mut header_lines: Vec<&str> = Vec::new();
    let mut hunks: Vec<DiffHunk> = Vec::new();
    let mut current: Option<HunkBuilder<'_>> = None;
    let mut old_ln = 0usize;
    let mut new_ln = 0usize;
    let mut seen_hunk = false;

    for line in raw_diff.lines() {
        if line.starts_with("@@ ") {
            seen_hunk = true;
            if let Some(builder) = current.take() {
                hunks.push(builder.finish(hunks.len(), &header_lines));
            }
            let mut parts = line.split_whitespace();
            let _at = parts.next();
            let old_tok = parts.next().unwrap_or("-0,0");
            let new_tok = parts.next().unwrap_or("+0,0");
            let (os, oc) = parse_hunk_range(old_tok);
            let (ns, nc) = parse_hunk_range(new_tok);
            old_ln = os;
            new_ln = ns;
            current = Some(HunkBuilder {
                header: line.to_string(),
                old_start: os,
                old_count: oc,
                new_start: ns,
                new_count: nc,
                raw_lines: Vec::new(),
                lines: Vec::new(),
            });
        } else if !seen_hunk {
            if line.starts_with("diff --git ")
                || line.starts_with("--- ")
                || line.starts_with("+++ ")
            {
                header_lines.push(line);
            }
        } else if let Some(ref mut b) = current {
            if let Some(rest) = line.strip_prefix('+') {
                b.raw_lines.push(line);
                b.lines.push(DiffLine {
                    kind: "add",
                    old_line: None,
                    new_line: Some(new_ln),
                    text: rest.to_string(),
                });
                new_ln += 1;
            } else if let Some(rest) = line.strip_prefix('-') {
                b.raw_lines.push(line);
                b.lines.push(DiffLine {
                    kind: "del",
                    old_line: Some(old_ln),
                    new_line: None,
                    text: rest.to_string(),
                });
                old_ln += 1;
            } else if let Some(rest) = line.strip_prefix(' ') {
                b.raw_lines.push(line);
                b.lines.push(DiffLine {
                    kind: "context",
                    old_line: Some(old_ln),
                    new_line: Some(new_ln),
                    text: rest.to_string(),
                });
                old_ln += 1;
                new_ln += 1;
            } else if line.starts_with('\\') {
                b.raw_lines.push(line);
            }
        }
    }
    if let Some(builder) = current {
        hunks.push(builder.finish(hunks.len(), &header_lines));
    }
    hunks
}
