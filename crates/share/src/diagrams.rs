//! Which Mermaid diagrams of a [`Snapshot`] still stand there as their source, and putting in the
//! pictures of them once a host that has a browser drew them.

use crate::conversation::{Block, Speaker};
use crate::richtext::{Diagrams, diagram_key, mermaid_sources, normalize_diagrams};
use crate::{CanvasSnapshot, Look, Snapshot};

/// The sources a canvas shows; `inside` has the pictures of the page around it.
fn missing_in_canvas(canvas: &CanvasSnapshot, inside: Option<&Diagrams>, out: &mut Vec<String>) {
    match canvas.kind.as_str() {
        "mermaid" if canvas.image.is_none() => out.push(diagram_key(&canvas.content)),
        "markdown" => missing_in_text(&canvas.content, inside.unwrap_or(&canvas.diagrams), out),
        _ => {}
    }
}

fn missing_in_text(markdown: &str, drawn: &Diagrams, out: &mut Vec<String>) {
    out.extend(
        mermaid_sources(markdown)
            .into_iter()
            .filter(|s| !drawn.contains_key(s)),
    );
}

impl Snapshot {
    /// The appearance of its page.
    pub fn look(&self) -> Look {
        match self {
            Self::Conversation(c) => c.look,
            Self::Canvas(c) => c.look,
            Self::Bundle { look, .. } => *look,
        }
    }

    /// The Mermaid sources the page shows as text because nobody drew them, each once.
    pub fn missing_diagrams(&self) -> Vec<String> {
        let mut found = Vec::new();
        match self {
            Self::Canvas(c) => missing_in_canvas(c, None, &mut found),
            Self::Conversation(c) => {
                let shown = c.turns.iter().filter(|t| t.role == Speaker::Assistant);
                for block in shown.flat_map(|t| &t.blocks) {
                    match block {
                        Block::Text { text, .. } => missing_in_text(text, &c.diagrams, &mut found),
                        Block::Canvas { canvas, .. } => {
                            missing_in_canvas(canvas, Some(&c.diagrams), &mut found);
                        }
                        _ => {}
                    }
                }
            }
            Self::Bundle { .. } => {}
        }
        let mut seen = std::collections::HashSet::new();
        found.retain(|s| !s.is_empty() && seen.insert(s.clone()));
        found
    }

    /// Puts in pictures of [`Self::missing_diagrams`]. What is there already stays, and anything
    /// that is not a picture is left out.
    pub fn add_missing_diagrams(&mut self, drawn: Diagrams) {
        let drawn = normalize_diagrams(drawn);
        let fill = |canvas: &mut CanvasSnapshot| {
            if canvas.kind == "mermaid" && canvas.image.is_none() {
                canvas.image = drawn.get(&diagram_key(&canvas.content)).cloned();
            }
        };
        let all = match self {
            Self::Canvas(c) => {
                fill(c);
                if c.kind != "markdown" {
                    return;
                }
                &mut c.diagrams
            }
            Self::Conversation(c) => {
                for block in c.turns.iter_mut().flat_map(|t| &mut t.blocks) {
                    if let Block::Canvas { canvas, .. } = block {
                        fill(canvas);
                    }
                }
                &mut c.diagrams
            }
            Self::Bundle { .. } => return,
        };
        for (source, url) in drawn {
            all.entry(source).or_insert(url);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ConversationSnapshot;
    use crate::conversation::Turn;

    const SVG: &str = "data:image/svg+xml;base64,PHN2Zy8+";
    const OWN: &str = "data:image/svg+xml;base64,b3du";

    fn canvas(kind: &str, content: &str) -> CanvasSnapshot {
        CanvasSnapshot {
            kind: kind.into(),
            content: content.into(),
            ..CanvasSnapshot::default()
        }
    }

    fn drawn(sources: &[&str]) -> Diagrams {
        sources.iter().map(|s| ((*s).into(), SVG.into())).collect()
    }

    #[test]
    fn canvases() {
        let mut s = Snapshot::Canvas(canvas("mermaid", "\r\npie\r\n  \"a\": 1\r\n"));
        assert_eq!(s.missing_diagrams(), ["pie\n  \"a\": 1"]);
        s.add_missing_diagrams(Diagrams::from([(
            "pie\n  \"a\": 1".into(),
            "data:text/html;base64,eA==".into(),
        )]));
        assert_eq!(s.missing_diagrams().len(), 1, "not a picture");
        s.add_missing_diagrams(drawn(&["pie\n  \"a\": 1"]));
        assert!(s.missing_diagrams().is_empty());
        assert!(s.to_html().contains(SVG));

        let mut c = canvas("markdown", "```mermaid\na\n```\n\n```mermaid\nb\n```\n");
        c.diagrams = Diagrams::from([("a".into(), OWN.into())]);
        let mut s = Snapshot::Canvas(c);
        assert_eq!(s.missing_diagrams(), ["b"]);
        s.add_missing_diagrams(drawn(&["a", "b"]));
        let page = s.to_html();
        assert!(
            page.contains(OWN) && page.contains(SVG),
            "the given one stays"
        );

        for kind in ["html", "svg"] {
            let s = Snapshot::Canvas(canvas(kind, "```mermaid\na\n```"));
            assert!(s.missing_diagrams().is_empty());
        }
        assert!(
            Snapshot::Canvas(canvas("mermaid", " \n"))
                .missing_diagrams()
                .is_empty()
        );
    }

    #[test]
    fn conversations() {
        let text = |s: &str| Block::Text {
            text: format!("```mermaid\n{s}\n```"),
            sources: vec![],
        };
        let shown = |c: CanvasSnapshot| Block::Canvas {
            call_id: "c".into(),
            canvas: c,
            height: None,
        };
        let turn = |role, blocks| Turn {
            seq: 0,
            role,
            blocks,
        };
        let mut s = Snapshot::Conversation(ConversationSnapshot {
            turns: vec![
                // What a person typed and what was thought are shown as typed.
                turn(Speaker::User, vec![text("typed")]),
                turn(
                    Speaker::Assistant,
                    vec![
                        Block::Thinking {
                            text: "```mermaid\nthought\n```".into(),
                        },
                        text("a"),
                        text("given"),
                        shown(canvas("markdown", "```mermaid\nb\n```\n```mermaid\na\n```")),
                        shown(canvas("mermaid", "c\n")),
                    ],
                ),
            ],
            diagrams: Diagrams::from([("given".into(), OWN.into())]),
            ..ConversationSnapshot::default()
        });
        assert_eq!(s.missing_diagrams(), ["a", "b", "c"]);
        s.add_missing_diagrams(drawn(&["a", "b", "c"]));
        assert!(s.missing_diagrams().is_empty());
        let page = s.to_html();
        assert_eq!(page.matches(SVG).count(), 4);
        assert_eq!(page.matches(OWN).count(), 1);
    }
}
