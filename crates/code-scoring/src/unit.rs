use crate::head::UnitKind;
use vertebrae_syntax::semantic::{DeclarationChange, DeclarationDiff, LineSpan};

/// What the model reads: one prompt task over some code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unit {
    Block(String),
    File(String),
    Function(String),
    Diff {
        after: String,
        diff: String,
    },
    Hunk {
        title: String,
        meta: String,
        text: String,
    },
    TestPair {
        production: String,
        tests: String,
    },
}

/// Inclusive source ranges for one hunk. A zero-line side is absent.
pub struct HunkLines {
    pub old: Option<LineSpan>,
    pub new: Option<LineSpan>,
}

impl HunkLines {
    fn touches(&self, declaration: &DeclarationDiff) -> bool {
        let overlaps = |side: Option<LineSpan>, span: LineSpan| {
            side.is_some_and(|range| range.overlaps(span.start, span.end))
        };
        let mut spans = declaration
            .parts
            .iter()
            .map(|part| part.spans())
            .filter(|pair| *pair != (None, None))
            .peekable();
        if spans.peek().is_some() {
            return spans.any(|(old, new)| match new {
                Some(span) => overlaps(self.new, span),
                None => old.is_some_and(|span| overlaps(self.old, span)),
            });
        }
        declaration.subject.as_ref().is_some_and(|s| {
            let (side, line) = if matches!(declaration.change, DeclarationChange::Removed { .. }) {
                (self.old, s.old_line)
            } else {
                (self.new, s.new_line)
            };
            side.zip(line)
                .is_some_and(|(range, line)| range.contains(line))
        })
    }
}

impl Unit {
    /// Build a training-format hunk from its unified diff and the semantic diff of its file.
    pub(crate) fn hunk(
        title: String,
        path: &str,
        declarations: &[DeclarationDiff],
        lines: HunkLines,
        hunk: &str,
    ) -> Self {
        let mut subjects: Vec<_> = declarations
            .iter()
            .filter(|d| lines.touches(d))
            .filter_map(|d| {
                Some((
                    d.subject.as_ref().filter(|s| !s.name.is_empty())?,
                    &d.change,
                ))
            })
            .collect();
        subjects.sort_by_key(|(s, _)| s.new_line.or(s.old_line));
        let meta = subjects
            .into_iter()
            .map(|(s, change)| {
                let change = match change {
                    DeclarationChange::Added { .. } => "added",
                    DeclarationChange::Removed { .. } => "removed",
                    DeclarationChange::Renamed { .. } => "renamed",
                    DeclarationChange::Moved { .. } => "moved",
                    DeclarationChange::Modified => "modified",
                };
                format!(
                    "{} {change} {}",
                    format!("{:?}", s.kind).to_lowercase(),
                    s.name
                )
            })
            .collect::<Vec<_>>()
            .join(" ");
        Self::Hunk {
            title,
            meta: format!("{path} {meta}"),
            text: hunk.to_string(),
        }
    }

    pub(crate) fn kind(&self) -> UnitKind {
        match self {
            Self::Block(_) => UnitKind::Block,
            Self::Hunk { .. } => UnitKind::Hunk,
            Self::Diff { .. } => UnitKind::Diff,
            Self::File(_) => UnitKind::File,
            Self::Function(_) => UnitKind::Function,
            Self::TestPair { .. } => UnitKind::TestPair,
        }
    }

    pub fn prompt(&self, lang: &str) -> String {
        match self {
            Self::Block(code) => format!("[TASK:BLOCK lang={lang}]\n{code}"),
            Self::File(code) => format!("[TASK:FILE lang={lang}]\n{code}"),
            Self::Function(code) => format!("[TASK:FN lang={lang}]\n{code}"),
            Self::Diff { after, diff } => {
                format!("[TASK:DIFF lang={lang}]\nCode:\n{after}\nDiff:\n{diff}")
            }
            Self::Hunk { title, meta, text } => {
                format!("[TASK:HUNK lang={lang}]\nTitle: {title}\nMeta: {meta}\nDiff:\n{text}")
            }
            Self::TestPair { production, tests } => {
                format!(
                    "[TASK:FILE lang={lang}]\nProduction Code:\n{production}\n\nTests:\n{tests}"
                )
            }
        }
    }
}
