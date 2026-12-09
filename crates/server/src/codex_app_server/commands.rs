//! Slash commands for Codex app-server chats.
//!
//! `codex app-server` has no command list of its own: the TUI's `/review`, `/compact`, `/plan`
//! and `/goal` are client features over dedicated requests, and skills are invoked with a
//! `skill` input item. Oort advertises the same commands and turns a prompt that starts with one
//! into the matching request.

use oort_codex_app_server::protocol::{ReviewTarget, SkillMetadata};
use serde_json::{Value, json};

use crate::external_agent::driver::{ExternalInputBlock, GoalAction};

/// A slash command read from the start of a prompt.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SlashCommand {
    Review(ReviewTarget),
    Compact,
    /// Switches to Plan mode; a prompt after it runs in that mode.
    Plan,
    /// `None` shows the current goal.
    Goal(Option<GoalAction>),
    Skill {
        name: String,
        path: String,
    },
}

const BUILTIN: [&str; 4] = ["review", "compact", "plan", "goal"];

/// The commands to advertise, in ACP `AvailableCommand` shape.
pub(crate) fn advertised(skills: &[SkillMetadata]) -> Vec<Value> {
    let mut out = vec![
        json!({
            "name": "review",
            "description": "Review uncommitted changes, a base branch, a commit, or custom instructions",
            "input": { "hint": "[base <branch> | commit <sha> | instructions]" },
        }),
        json!({
            "name": "compact",
            "description": "Summarize the conversation to free up context",
        }),
        json!({
            "name": "plan",
            "description": "Switch to Plan mode: Codex plans before changing anything",
            "input": { "hint": "[prompt]" },
        }),
        json!({
            "name": "goal",
            "description": "Set, pause, resume, or clear the thread goal (no argument shows it)",
            "input": { "hint": "[objective | pause | resume | clear]" },
        }),
    ];
    for s in invocable(skills) {
        out.push(json!({
            "name": s.name,
            "description": s.summary(),
            "input": { "hint": "[instructions]" },
        }));
    }
    out
}

fn invocable(skills: &[SkillMetadata]) -> impl Iterator<Item = &SkillMetadata> {
    skills
        .iter()
        .filter(|s| s.enabled && !s.name.is_empty() && !BUILTIN.contains(&s.name.as_str()))
}

/// Reads a slash command at the start of `blocks`, leaving only the text after it (and any
/// other blocks) behind.
pub(crate) fn take(
    blocks: &mut Vec<ExternalInputBlock>,
    skills: &[SkillMetadata],
) -> Option<SlashCommand> {
    let Some(ExternalInputBlock::Text(text)) = blocks.first() else {
        return None;
    };
    let line = text.trim_start().strip_prefix('/')?;
    let end = line.find(char::is_whitespace).unwrap_or(line.len());
    let (name, rest) = (&line[..end], line[end..].trim());
    let cmd = match name {
        "review" => SlashCommand::Review(review_target(rest)),
        "compact" => SlashCommand::Compact,
        "plan" => SlashCommand::Plan,
        "goal" => SlashCommand::Goal(goal_action(rest)),
        _ => {
            let s = invocable(skills).find(|s| s.name == name)?;
            SlashCommand::Skill {
                name: s.name.clone(),
                path: s.path.clone(),
            }
        }
    };
    // The arguments of `/review` and `/goal` are used up; the others pass on as the prompt.
    let rest = match cmd {
        SlashCommand::Review(_) | SlashCommand::Goal(_) | SlashCommand::Compact => String::new(),
        _ => rest.to_string(),
    };
    if rest.is_empty() {
        blocks.remove(0);
    } else {
        blocks[0] = ExternalInputBlock::Text(rest);
    }
    Some(cmd)
}

fn review_target(args: &str) -> ReviewTarget {
    let (word, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
    let rest = rest.trim();
    match word {
        "" => ReviewTarget::UncommittedChanges,
        "base" if !rest.is_empty() => ReviewTarget::BaseBranch {
            branch: rest.to_string(),
        },
        "commit" if !rest.is_empty() => ReviewTarget::Commit {
            sha: rest.to_string(),
            title: None,
        },
        _ => ReviewTarget::Custom {
            instructions: args.to_string(),
        },
    }
}

fn goal_action(args: &str) -> Option<GoalAction> {
    match args {
        "" => None,
        "pause" => Some(GoalAction::Pause),
        "resume" => Some(GoalAction::Resume),
        "clear" => Some(GoalAction::Clear),
        objective => Some(GoalAction::Set {
            objective: objective.to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(name: &str) -> SkillMetadata {
        serde_json::from_value(json!({ "name": name, "description": "d", "path": "/s/SKILL.md" }))
            .unwrap()
    }

    fn parse(text: &str) -> (Option<SlashCommand>, Vec<ExternalInputBlock>) {
        let mut blocks = vec![ExternalInputBlock::text(text)];
        let cmd = take(&mut blocks, &[skill("lint"), skill("review")]);
        (cmd, blocks)
    }

    #[test]
    fn reads_commands_and_keeps_the_prompt_after_them() {
        assert_eq!(
            parse("/review").0,
            Some(SlashCommand::Review(ReviewTarget::UncommittedChanges))
        );
        assert_eq!(
            parse("/review base main").0,
            Some(SlashCommand::Review(ReviewTarget::BaseBranch {
                branch: "main".into()
            }))
        );
        assert_eq!(
            parse("/review look at errors").0,
            Some(SlashCommand::Review(ReviewTarget::Custom {
                instructions: "look at errors".into()
            }))
        );
        let (cmd, blocks) = parse("/plan add a cache");
        assert_eq!(cmd, Some(SlashCommand::Plan));
        assert!(matches!(&blocks[..], [ExternalInputBlock::Text(t)] if t == "add a cache"));
        assert_eq!(
            parse("/goal pause").0,
            Some(SlashCommand::Goal(Some(GoalAction::Pause)))
        );
        assert_eq!(parse("/goal").0, Some(SlashCommand::Goal(None)));

        let (cmd, blocks) = parse("/lint src");
        assert_eq!(
            cmd,
            Some(SlashCommand::Skill {
                name: "lint".into(),
                path: "/s/SKILL.md".into()
            })
        );
        assert!(matches!(&blocks[..], [ExternalInputBlock::Text(t)] if t == "src"));

        // Unknown commands and plain text go to Codex unchanged.
        let (cmd, blocks) = parse("/unknown x");
        assert!(cmd.is_none());
        assert_eq!(blocks.len(), 1);
        assert!(parse("hello /review").0.is_none());
    }

    #[test]
    fn a_skill_named_like_a_builtin_is_not_advertised_twice() {
        let names: Vec<_> = advertised(&[skill("lint"), skill("review")])
            .iter()
            .map(|c| c["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names, ["review", "compact", "plan", "goal", "lint"]);
    }
}
