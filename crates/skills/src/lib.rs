//! Skills: reusable instructions (`SKILL.md`) that an agent loads on demand.
//!
//! Sources: `<dir>/<skill>/SKILL.md` files (read-only here; edit the file) and the database
//! ([`oort_agent::SkillStore`], editable from the UI). [`SkillRegistry`] merges both; on a name
//! clash the database wins.
//!
//! Prefix-cache contract (progressive disclosure): a session freezes only the sorted
//! `name — description` index ([`index_text`]) at creation; bodies are fetched later as tool
//! results (`load_skill`) or appended user messages (`/name`), never into the frozen prefix.

pub mod frontmatter;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use oort_agent::{SkillExecutionMode, SkillInvocation, SkillRecord, SkillStore, StoreError};
use serde::Serialize;
use tokio::sync::RwLock;

/// Where a skill comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SkillSource {
    File {
        path: PathBuf,
    },
    /// Bundled with a plugin (#43), named `<plugin>:<skill>`.
    Plugin {
        plugin: String,
        path: PathBuf,
    },
    Db,
    /// Served by an MCP server (the skills extension), approved by the user for the files
    /// `fingerprint` names. Named `<server>:<skill>`.
    Mcp {
        server_id: String,
        server: String,
        uri: String,
        fingerprint: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skill {
    /// DB id, or `file:<name>` for file skills.
    pub id: String,
    pub name: String,
    pub description: String,
    pub body: String,
    pub allowed_tools: Vec<String>,
    pub tags: Vec<String>,
    /// `/name` invocation settings (`user_invocable`, `argument_hint`, `execution_mode`,
    /// `subagent_profile` in the frontmatter).
    #[serde(flatten)]
    pub invocation: SkillInvocation,
    pub source: SkillSource,
    /// Of a database skill: how often its content was saved. `save_skill` needs it to change one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<i64>,
    pub updated_at: i64,
}

impl Skill {
    pub fn is_editable(&self) -> bool {
        self.source == SkillSource::Db
    }

    /// The body for an explicit invocation, with `$ARGUMENTS` replaced (appended at the end
    /// when the body does not use it), wrapped for [`oort_agent::skill_inject`].
    pub fn invocation_block(&self, arguments: Option<&str>) -> String {
        let args = arguments.map(str::trim).unwrap_or("");
        let mut body = self.body.clone();
        if body.contains("$ARGUMENTS") {
            body = body.replace("$ARGUMENTS", args);
        } else if !args.is_empty() {
            body.push_str(&format!("\n\nArguments: {args}"));
        }
        oort_agent::skill_inject::active_skill_block(&self.name, &body)
    }

    /// What `load_skill` / `/name` deliver to the model.
    pub fn render_body(&self) -> String {
        let mut out = match self.version {
            Some(v) => format!("<skill name=\"{}\" version=\"{v}\">\n", self.name),
            None => format!("<skill name=\"{}\">\n", self.name),
        };
        if !self.allowed_tools.is_empty() {
            out.push_str(&format!(
                "Suggested tools: {}\n\n",
                self.allowed_tools.join(", ")
            ));
        }
        out.push_str(&self.body);
        out.push_str("\n</skill>");
        out
    }
}

impl From<SkillRecord> for Skill {
    fn from(r: SkillRecord) -> Self {
        Self {
            id: r.id,
            name: r.name,
            description: r.description,
            body: r.body,
            allowed_tools: r.allowed_tools,
            tags: r.tags,
            invocation: r.invocation,
            source: SkillSource::Db,
            version: Some(r.version),
            updated_at: r.updated_at,
        }
    }
}

/// Valid skill name: `[a-z0-9-]{1,64}`, not starting or ending with `-`.
pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

pub const FILE_PREFIX: &str = "file:";

/// Ids of plugin skills start with this.
pub const PLUGIN_PREFIX: &str = "plugin:";

/// Ids of MCP skills start with this.
pub const MCP_PREFIX: &str = "mcp:";

/// A server name as a skill namespace: lowercase letters, digits and `-`.
pub fn namespace_of(server: &str) -> String {
    let raw: String = server
        .chars()
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = raw.trim_matches('-');
    let mut ns: String = trimmed.chars().take(64).collect();
    ns = ns.trim_end_matches('-').to_string();
    if ns.is_empty() { "mcp".into() } else { ns }
}

/// An MCP server's `SKILL.md` (already verified against its digest) as a skill.
///
/// Its frontmatter must agree with what the server listed (`listed_name`,
/// `listed_description`). `allowed_tools` is dropped: a remote skill does not get to pre-approve
/// tools.
pub fn parse_mcp_skill(
    server_id: &str,
    server: &str,
    uri: &str,
    fingerprint: &str,
    text: &str,
    listed_name: &str,
    listed_description: &str,
) -> Result<Skill, String> {
    let mut skill = parse_skill_file(&Path::new(listed_name).join("SKILL.md"), text, 0)?;
    if skill.name != listed_name {
        return Err(format!(
            "SKILL.md names `{}` but the server listed `{listed_name}`",
            skill.name
        ));
    }
    if skill.description.trim() != listed_description.trim() {
        return Err(format!(
            "SKILL.md of `{listed_name}` does not match the listed description"
        ));
    }
    let ns = namespace_of(server);
    skill.id = format!("{MCP_PREFIX}{server_id}:{}", skill.name);
    skill.name = format!("{ns}:{}", skill.name);
    skill.allowed_tools.clear();
    skill.source = SkillSource::Mcp {
        server_id: server_id.to_string(),
        server: server.to_string(),
        uri: uri.to_string(),
        fingerprint: fingerprint.to_string(),
    };
    Ok(skill)
}

/// What can follow `/`: a skill name, or a plugin's `<plugin>:<skill>`.
pub fn valid_command(name: &str) -> bool {
    match name.split_once(':') {
        Some((plugin, skill)) => valid_name(plugin) && valid_name(skill),
        None => valid_name(name),
    }
}

/// Reads a plugin's skill. Its name comes from the frontmatter, else from the file (or, for a
/// `SKILL.md`, its directory).
pub fn load_plugin_skill(plugin: &str, path: &Path) -> Result<Skill, String> {
    let fail = |e: String| format!("{}: {e}", path.display());
    let text = std::fs::read_to_string(path).map_err(|e| fail(e.to_string()))?;
    let as_skill_md = match path.file_stem() {
        Some(stem) if stem != "SKILL" => Path::new(stem).join("SKILL.md"),
        _ => path.to_path_buf(),
    };
    let mut skill = parse_skill_file(&as_skill_md, &text, mtime_ms(path)).map_err(fail)?;
    skill.id = format!("{PLUGIN_PREFIX}{plugin}:{}", skill.name);
    skill.name = format!("{plugin}:{}", skill.name);
    skill.source = SkillSource::Plugin {
        plugin: plugin.to_string(),
        path: path.to_path_buf(),
    };
    Ok(skill)
}

fn mtime_ms(path: &Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Parses one `SKILL.md`. The name defaults to the directory name.
pub fn parse_skill_file(path: &Path, text: &str, mtime_ms: i64) -> Result<Skill, String> {
    let (front, body) = frontmatter::parse(text).map_err(|e| e.to_string())?;
    let dir_name = path
        .parent()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let name = front
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or(dir_name);
    if !valid_name(&name) {
        return Err(format!(
            "invalid skill name {name:?} (use lowercase letters, digits and -)"
        ));
    }
    let description = front
        .get("description")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .ok_or("`description` is required")?
        .to_string();
    let list = |k: &str| front.get(k).map(|v| v.to_list()).unwrap_or_default();
    let text = |k: &str| {
        front
            .get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    let execution_mode = match text("execution_mode").as_deref() {
        None | Some("inline") => SkillExecutionMode::Inline,
        Some("subagent") => SkillExecutionMode::Subagent,
        Some(other) => {
            return Err(format!(
                "execution_mode must be inline or subagent, not {other:?}"
            ));
        }
    };
    let invocation = SkillInvocation {
        user_invocable: !matches!(
            text("user_invocable").as_deref(),
            Some("false" | "no" | "0")
        ),
        argument_hint: text("argument_hint"),
        execution_mode,
        subagent_profile: text("subagent_profile"),
    };
    Ok(Skill {
        id: format!("{FILE_PREFIX}{name}"),
        name,
        description,
        body,
        allowed_tools: list("allowed_tools"),
        tags: list("tags"),
        invocation,
        source: SkillSource::File {
            path: path.to_path_buf(),
        },
        version: None,
        updated_at: mtime_ms,
    })
}

/// Reads `<dir>/*/SKILL.md` for every dir (missing dirs are skipped). Returns skills sorted by
/// name and human-readable warnings for files that could not be used.
pub fn scan_dirs(dirs: &[PathBuf]) -> (Vec<Skill>, Vec<String>) {
    let mut skills: Vec<Skill> = Vec::new();
    let mut warnings = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path().join("SKILL.md"))
            .filter(|p| p.is_file())
            .collect();
        paths.sort();
        for path in paths {
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => {
                    warnings.push(format!("{}: {e}", path.display()));
                    continue;
                }
            };
            match parse_skill_file(&path, &text, mtime_ms(&path)) {
                Ok(skill) if skills.iter().any(|s| s.name == skill.name) => warnings.push(format!(
                    "{}: duplicate skill name `{}` (first one wins)",
                    path.display(),
                    skill.name
                )),
                Ok(skill) => skills.push(skill),
                Err(e) => warnings.push(format!("{}: {e}", path.display())),
            }
        }
    }
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    (skills, warnings)
}

/// The frozen, sorted index of a session's skills (only names and descriptions).
pub fn index_text(skills: &[Skill]) -> String {
    let mut sorted: Vec<&Skill> = skills.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let mut out = String::from(
        "<available_skills>\nLoad a skill's full instructions with the `load_skill` tool when it is relevant. Skills added later are found with `search_skills`.\n",
    );
    for s in sorted {
        let desc: String = s
            .description
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        out.push_str(&format!("- {}: {}\n", s.name, desc));
    }
    out.push_str("</available_skills>");
    out
}

/// File and database skills behind one interface.
pub struct SkillRegistry {
    dirs: Vec<PathBuf>,
    store: Arc<dyn SkillStore>,
    files: RwLock<(Vec<Skill>, Vec<String>)>,
    /// Skills of the enabled plugins.
    plugins: RwLock<Vec<Skill>>,
    /// Approved skills of MCP servers, by server id.
    mcp: RwLock<std::collections::BTreeMap<String, Vec<Skill>>>,
}

impl SkillRegistry {
    /// Scans `dirs` once; call [`Self::reload`] to rescan.
    pub fn new(dirs: Vec<PathBuf>, store: Arc<dyn SkillStore>) -> Self {
        let scanned = scan_dirs(&dirs);
        for w in &scanned.1 {
            tracing::warn!(warning = %w, "skill skipped");
        }
        Self {
            dirs,
            store,
            files: RwLock::new(scanned),
            plugins: RwLock::default(),
            mcp: RwLock::default(),
        }
    }

    /// Replaces the (approved) skills of MCP server `server_id`; empty removes them.
    pub async fn set_mcp_skills(&self, server_id: &str, skills: Vec<Skill>) {
        let mut mcp = self.mcp.write().await;
        if skills.is_empty() {
            mcp.remove(server_id);
        } else {
            mcp.insert(server_id.to_string(), skills);
        }
    }

    /// Replaces the skills that plugins provide.
    pub async fn set_plugin_skills(&self, skills: Vec<Skill>) {
        *self.plugins.write().await = skills;
    }

    pub fn dirs(&self) -> &[PathBuf] {
        &self.dirs
    }

    pub fn store(&self) -> &Arc<dyn SkillStore> {
        &self.store
    }

    /// Rescans the directories; returns the number of file skills and the warnings.
    pub async fn reload(&self) -> (usize, Vec<String>) {
        let dirs = self.dirs.clone();
        let scanned = tokio::task::spawn_blocking(move || scan_dirs(&dirs))
            .await
            .unwrap_or_default();
        let out = (scanned.0.len(), scanned.1.clone());
        *self.files.write().await = scanned;
        out
    }

    pub async fn warnings(&self) -> Vec<String> {
        self.files.read().await.1.clone()
    }

    /// All skills sorted by name; a database skill shadows a file skill with the same name.
    pub async fn list(&self) -> Result<Vec<Skill>, StoreError> {
        let mut all: Vec<Skill> = self
            .store
            .list_skills()
            .await?
            .into_iter()
            .map(Skill::from)
            .collect();
        for f in &self.files.read().await.0 {
            if !all.iter().any(|s| s.name == f.name) {
                all.push(f.clone());
            }
        }
        // Namespaced, so they never clash with the others.
        all.extend(self.plugins.read().await.iter().cloned());
        for skills in self.mcp.read().await.values() {
            for s in skills {
                // Two servers with names that map to one namespace: the first keeps it.
                if !all.iter().any(|x| x.name == s.name) {
                    all.push(s.clone());
                }
            }
        }
        all.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(all)
    }

    pub async fn get(&self, id: &str) -> Result<Skill, StoreError> {
        if id.starts_with(FILE_PREFIX) {
            return self
                .files
                .read()
                .await
                .0
                .iter()
                .find(|s| s.id == id)
                .cloned()
                .ok_or_else(|| StoreError::NotFound(id.to_string()));
        }
        if id.starts_with(PLUGIN_PREFIX) {
            return self
                .plugins
                .read()
                .await
                .iter()
                .find(|s| s.id == id)
                .cloned()
                .ok_or_else(|| StoreError::NotFound(id.to_string()));
        }
        if id.starts_with(MCP_PREFIX) {
            return self
                .mcp
                .read()
                .await
                .values()
                .flatten()
                .find(|s| s.id == id)
                .cloned()
                .ok_or_else(|| StoreError::NotFound(id.to_string()));
        }
        Ok(self.store.get_skill(id).await?.into())
    }

    /// The skill currently answering to `name` (database first).
    pub async fn by_name(&self, name: &str) -> Result<Option<Skill>, StoreError> {
        Ok(self.list().await?.into_iter().find(|s| s.name == name))
    }

    /// Resolves ids (deduplicated, sorted by name); unknown ids are an error.
    pub async fn resolve(&self, ids: &[String]) -> Result<Vec<Skill>, StoreError> {
        let mut out: Vec<Skill> = Vec::new();
        for id in ids {
            let s = self.get(id).await?;
            if !out.iter().any(|x| x.name == s.name) {
                out.push(s);
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemStore(Mutex<Vec<SkillRecord>>);

    #[async_trait::async_trait]
    impl SkillStore for MemStore {
        async fn list_skills(&self) -> Result<Vec<SkillRecord>, StoreError> {
            Ok(self.0.lock().unwrap().clone())
        }
        async fn get_skill(&self, id: &str) -> Result<SkillRecord, StoreError> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .find(|s| s.id == id)
                .cloned()
                .ok_or_else(|| StoreError::NotFound(id.into()))
        }
        async fn create_skill(&self, rec: &SkillRecord) -> Result<(), StoreError> {
            self.0.lock().unwrap().push(rec.clone());
            Ok(())
        }
        async fn update_skill(&self, _: &SkillRecord) -> Result<(), StoreError> {
            Ok(())
        }
        async fn update_skill_at(&self, _: &SkillRecord, _: i64) -> Result<(), StoreError> {
            Ok(())
        }
        async fn delete_skill(&self, _: &str) -> Result<(), StoreError> {
            Ok(())
        }
        async fn list_skill_versions(&self, _: &str) -> Result<Vec<SkillRecord>, StoreError> {
            Ok(vec![])
        }
        async fn get_skill_settings(&self) -> Result<oort_agent::SkillSettings, StoreError> {
            Ok(Default::default())
        }
        async fn save_skill_settings(
            &self,
            _: &oort_agent::SkillSettings,
        ) -> Result<(), StoreError> {
            Ok(())
        }
    }

    fn write(dir: &Path, name: &str, text: &str) {
        std::fs::create_dir_all(dir.join(name)).unwrap();
        std::fs::write(dir.join(name).join("SKILL.md"), text).unwrap();
    }

    #[tokio::test]
    async fn scans_merges_and_indexes_deterministically() {
        let dir = std::env::temp_dir().join(format!("oort-skills-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write(&dir, "zeta", "---\ndescription: Last one\n---\nZ body");
        write(
            &dir,
            "alpha",
            "---\nname: alpha\ndescription: First\nallowed_tools: [read_file]\n---\nA body",
        );
        write(&dir, "broken", "no frontmatter");
        write(&dir, "Bad_Name", "---\ndescription: x\n---\n");
        write(
            &dir,
            "shadowed",
            "---\ndescription: from file\n---\nfile body",
        );

        let store = Arc::new(MemStore::default());
        store
            .create_skill(&SkillRecord {
                id: "db1".into(),
                name: "shadowed".into(),
                description: "from db".into(),
                body: "db body".into(),
                allowed_tools: vec![],
                tags: vec![],
                invocation: Default::default(),
                version: 1,
                author: Default::default(),
                session_id: None,
                created_at: 0,
                updated_at: 0,
            })
            .await
            .unwrap();
        let reg = SkillRegistry::new(vec![dir.clone(), dir.join("missing")], store);
        let warnings = reg.warnings().await;
        assert_eq!(warnings.len(), 2, "{warnings:?}");

        let all = reg.list().await.unwrap();
        let names: Vec<(&str, &str)> = all
            .iter()
            .map(|s| (s.name.as_str(), s.id.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("alpha", "file:alpha"),
                ("shadowed", "db1"),
                ("zeta", "file:zeta")
            ]
        );
        assert!(!all[0].is_editable() && all[1].is_editable());
        assert!(all[0].render_body().contains("Suggested tools: read_file"));
        assert_eq!(
            reg.by_name("shadowed").await.unwrap().unwrap().body,
            "db body"
        );

        // Index: names + descriptions only, sorted regardless of the requested order.
        let picked = reg
            .resolve(&["file:zeta".into(), "file:alpha".into(), "file:alpha".into()])
            .await
            .unwrap();
        let idx = index_text(&picked);
        assert_eq!(idx, index_text(&[picked[1].clone(), picked[0].clone()]));
        assert!(idx.find("- alpha: First").unwrap() < idx.find("- zeta: Last one").unwrap());
        assert!(!idx.contains("A body"), "bodies are never in the index");
        assert!(reg.resolve(&["file:nope".into()]).await.is_err());

        // Reload picks up new files.
        write(&dir, "beta", "---\ndescription: New\n---\nB");
        assert_eq!(reg.reload().await.0, 4);
        assert!(reg.by_name("beta").await.unwrap().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invocation_metadata_and_arguments() {
        let s = parse_skill_file(
            Path::new("/x/deep/SKILL.md"),
            "---\ndescription: d\nuser_invocable: false\nargument_hint: <topic>\nexecution_mode: subagent\nsubagent_profile: researcher\n---\nResearch $ARGUMENTS deeply.",
            0,
        )
        .unwrap();
        assert!(!s.invocation.user_invocable);
        assert_eq!(s.invocation.argument_hint.as_deref(), Some("<topic>"));
        assert_eq!(s.invocation.execution_mode, SkillExecutionMode::Subagent);
        assert_eq!(s.invocation.subagent_profile.as_deref(), Some("researcher"));
        assert!(
            s.invocation_block(Some("rust async"))
                .contains("Research rust async deeply.")
        );
        let plain = parse_skill_file(
            Path::new("/x/p/SKILL.md"),
            "---\ndescription: d\n---\nBody",
            0,
        )
        .unwrap();
        assert!(plain.invocation.user_invocable);
        assert!(
            plain
                .invocation_block(Some("x"))
                .contains("Body\n\nArguments: x")
        );
        assert!(
            parse_skill_file(
                Path::new("/x/q/SKILL.md"),
                "---\ndescription: d\nexecution_mode: other\n---\n",
                0
            )
            .is_err()
        );
    }

    #[test]
    fn names() {
        assert!(valid_name("code-review2"));
        for bad in ["", "-x", "x-", "Has", "a_b", "a b"] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn mcp_skills_are_namespaced_and_checked_against_the_listing() {
        let text =
            "---\nname: greet\ndescription: Greets\nallowed_tools: run_command\n---\n\nHi.\n";
        let s = parse_mcp_skill(
            "srv1",
            "My Server",
            "skill://x/greet/SKILL.md",
            "sha256:ab",
            text,
            "greet",
            "Greets",
        )
        .unwrap();
        assert_eq!(s.name, "my-server:greet");
        assert_eq!(s.id, "mcp:srv1:greet");
        assert!(s.allowed_tools.is_empty());
        assert!(valid_command(&s.name));
        assert!(parse_mcp_skill("srv1", "m", "u", "f", text, "other", "Greets").is_err());
        assert!(parse_mcp_skill("srv1", "m", "u", "f", text, "greet", "Something else").is_err());
        assert_eq!(namespace_of("__"), "mcp");
    }

    #[tokio::test]
    async fn approved_mcp_skills_are_listed_and_found() {
        let reg = SkillRegistry::new(vec![], Arc::new(MemStore::default()));
        let text = "---\nname: greet\ndescription: Greets\n---\n\nHi.\n";
        let s = parse_mcp_skill("srv1", "mock", "u", "f", text, "greet", "Greets").unwrap();
        reg.set_mcp_skills("srv1", vec![s.clone()]).await;
        assert_eq!(reg.by_name("mock:greet").await.unwrap(), Some(s.clone()));
        assert_eq!(reg.get("mcp:srv1:greet").await.unwrap(), s);
        reg.set_mcp_skills("srv1", vec![]).await;
        assert!(reg.by_name("mock:greet").await.unwrap().is_none());
    }
}
