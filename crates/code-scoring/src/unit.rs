use crate::head::UnitKind;
use std::fmt;
use vertebrae_syntax::semantic::{DeclarationChange, DeclarationDiff, DeclarationKind, LineSpan};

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

/// How a hunk changes a declaration it touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Removed,
    Renamed,
    Moved,
    Modified,
}

impl ChangeKind {
    fn of(change: &DeclarationChange) -> Self {
        match change {
            DeclarationChange::Added { .. } => Self::Added,
            DeclarationChange::Removed { .. } => Self::Removed,
            DeclarationChange::Renamed { .. } => Self::Renamed,
            DeclarationChange::Moved { .. } => Self::Moved,
            DeclarationChange::Modified => Self::Modified,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Removed => "removed",
            Self::Renamed => "renamed",
            Self::Moved => "moved",
            Self::Modified => "modified",
        }
    }
}

/// A named declaration a hunk touches, displayed as its prompt names it:
/// `function modified run`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Touched {
    pub kind: DeclarationKind,
    pub change: ChangeKind,
    pub name: String,
}

impl fmt::Display for Touched {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {} {}",
            self.kind.as_str(),
            self.change.as_str(),
            self.name
        )
    }
}

impl HunkLines {
    /// The named declarations these lines touch, top to bottom.
    pub fn touched(&self, declarations: &[DeclarationDiff]) -> Vec<Touched> {
        let mut subjects: Vec<_> = declarations
            .iter()
            .filter(|declaration| self.touches(declaration))
            .filter_map(|declaration| {
                Some((
                    declaration
                        .subject
                        .as_ref()
                        .filter(|s| !s.name.is_empty())?,
                    &declaration.change,
                ))
            })
            .collect();
        subjects.sort_by_key(|(subject, _)| subject.new_line.or(subject.old_line));

        subjects
            .into_iter()
            .map(|(subject, change)| Touched {
                kind: subject.kind,
                change: ChangeKind::of(change),
                name: subject.name.clone(),
            })
            .collect()
    }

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
        let meta = lines
            .touched(declarations)
            .iter()
            .map(Touched::to_string)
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
