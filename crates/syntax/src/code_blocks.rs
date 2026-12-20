//! A new file cut into code blocks a reviewer reads one at a time, for a
//! hunk walk's steps.
//!
//! One block per declaration, with its doc comments and attributes. A
//! declaration longer than [`LONG_LINES`] opens into its members (a
//! module's or class's items, an impl's methods), its header going
//! with the first and its closing lines with the last. Neighbours of one
//! family (imports, types, values, calls, functions) merge while either is
//! short, imports whatever their size, within [`MAX_LINES`]; a short block
//! left alone goes with the block after it, as a preamble, never onto the
//! end of the one before, unless it ends the file.

use crate::semantic::LineSpan;
use crate::Grammar;
use std::time::{Duration, Instant};
use tree_sitter::Node;

/// Blocks with fewer non-blank lines are short.
pub const MIN_LINES: usize = 6;
/// Merged neighbours stay within this many lines.
pub const MAX_LINES: usize = 60;
/// A declaration longer than this opens into its members.
pub const LONG_LINES: usize = 60;

/// A file the parser cannot finish within this is left whole.
const PARSE_TIME: Duration = Duration::from_secs(2);

/// The languages cut, by extension; others are not.
const EXTENSIONS: &[&str] = &["ex", "exs", "rs", "py", "ts", "tsx", "js", "jsx", "mjs"];

/// Nodes that lead the declaration after them.
const LEAD: &[&str] = &[
    "comment",
    "line_comment",
    "block_comment",
    "attribute_item",
    "inner_attribute_item",
    "decorator",
];

/// Elixir module attributes that document the declaration after them.
const LEAD_ATTRIBUTES: &[&str] = &[
    "@doc",
    "@spec",
    "@impl",
    "@deprecated",
    "@typedoc",
    "@moduledoc",
];

/// Nodes whose children are members read one after another.
const LISTS: &[&str] = &[
    "program",
    "source_file",
    "module",
    "source",
    "block",
    "statement_block",
    "declaration_list",
    "class_body",
    "do_block",
    "object",
    "array",
    "switch_body",
    "match_block",
    "enum_variant_list",
    "field_declaration_list",
    "interface_body",
    "object_type",
    "enum_body",
    "jsx_element",
];

const IMPORTS: &[&str] = &[
    "import_statement",
    "import_from_statement",
    "future_import_statement",
    "use_declaration",
    "extern_crate_declaration",
];
const TYPES: &[&str] = &[
    "interface_declaration",
    "type_alias_declaration",
    "enum_declaration",
    "struct_item",
    "enum_item",
    "union_item",
    "type_item",
];
const VALUES: &[&str] = &[
    "lexical_declaration",
    "variable_declaration",
    "const_item",
    "static_item",
    "let_declaration",
];

fn is_elixir_import(text: &str) -> bool {
    ["alias", "import", "require", "use"].iter().any(|kw| {
        text.strip_prefix(kw).is_some_and(|rest| {
            rest.chars()
                .next()
                .is_none_or(|c| !c.is_alphanumeric() && c != '_')
        })
    })
}

fn elixir_function_name(text: &str) -> Option<&str> {
    let rest = text.trim_start();
    let after = [
        "defmacrop",
        "defmacro",
        "defguardp",
        "defguard",
        "defp",
        "def",
    ]
    .iter()
    .find_map(|kw| rest.strip_prefix(kw))?;
    let name = after.trim_start();
    if name.len() == after.len() {
        return None;
    }
    let len = name
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'?' | b'!'))
        .count();
    (len > 0).then(|| &name[..len])
}

/// The source's code blocks, 1-based and inclusive, in order and without
/// overlap; every non-blank line is in one. `None` when the path is not one
/// of the languages cut or the source does not parse in time.
pub fn code_blocks(path: &str, source: &str) -> Option<Vec<LineSpan>> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let extension = name.rsplit_once('.')?.1;
    if !EXTENSIONS.contains(&extension) {
        return None;
    }
    let grammar = Grammar::for_path(path)?;
    let tree = grammar.parse_with_deadline(source, Some(Instant::now() + PARSE_TIME))?;
    let lines: Vec<&str> = source.lines().collect();
    let cutter = Cutter {
        source,
        lines: &lines,
    };
    let root = tree.root_node();
    let mut cursor = root.walk();
    let children: Vec<_> = root.named_children(&mut cursor).collect();
    let units = cutter.units(&children);
    Some(cutter.blocks(&group(units)))
}

/// A declaration (or run of them) and the 0-based rows it spans, inclusive.
#[derive(Debug, Clone, Copy)]
struct Unit {
    start: usize,
    end: usize,
    family: &'static str,
    filled: usize,
}

struct Cutter<'s> {
    source: &'s str,
    lines: &'s [&'s str],
}

impl<'s> Cutter<'s> {
    fn text(&self, node: Node<'_>) -> &'s str {
        &self.source[node.start_byte()..node.end_byte()]
    }

    fn filled(&self, start: usize, end: usize) -> usize {
        let to = (end + 1).min(self.lines.len());
        self.lines[start.min(to)..to]
            .iter()
            .filter(|line| !line.trim().is_empty())
            .count()
    }

    fn lead(&self, node: Node<'_>) -> bool {
        LEAD.contains(&node.kind())
            || (node.kind() == "unary_operator"
                && LEAD_ATTRIBUTES
                    .iter()
                    .any(|attribute| self.text(node).trim_start().starts_with(attribute)))
    }

    /// What a declaration is, for merging its neighbours.
    fn family(&self, node: Node<'_>) -> &'static str {
        let kind = node.kind();
        if let Some(inner) = node.child_by_field_name("declaration") {
            return self.family(inner);
        }
        if kind == "export_statement" && node.child_by_field_name("source").is_some() {
            return "import";
        }
        if IMPORTS.contains(&kind) || (kind == "call" && is_elixir_import(self.text(node))) {
            return "import";
        }
        if TYPES.contains(&kind) {
            return "type";
        }
        if VALUES.contains(&kind)
            || (kind == "expression_statement"
                && node
                    .named_child(0)
                    .is_some_and(|child| child.kind() == "assignment"))
        {
            return "value";
        }
        match kind {
            "expression_statement" | "call" => "call",
            "function_declaration"
            | "function_item"
            | "function_definition"
            | "method_definition"
            | "decorated_definition" => "function",
            _ => "other",
        }
    }

    /// The members a long declaration opens into: its body's, through
    /// wrappers such as an export, a variable or a call's last argument.
    fn members(&self, node: Node<'s>) -> Option<Vec<Node<'s>>> {
        let rows = |node: Node<'_>| node.end_position().row - node.start_position().row + 1;
        let mut node = node;
        for _ in 0..12 {
            if matches!(
                node.kind(),
                "function_declaration"
                    | "function_definition"
                    | "function_item"
                    | "method_definition"
                    | "arrow_function"
                    | "function_expression"
                    | "generator_function"
                    | "generator_function_declaration"
                    | "anonymous_function"
                    | "closure_expression"
                    | "lambda"
            ) || (node.kind() == "call" && elixir_function_name(self.text(node)).is_some())
            {
                return None;
            }
            let mut cursor = node.walk();
            let named: Vec<_> = node.named_children(&mut cursor).collect();
            if LISTS.contains(&node.kind()) {
                return match named.as_slice() {
                    [] => None,
                    [only] => {
                        node = *only;
                        continue;
                    }
                    _ => Some(named),
                };
            }
            if let Some(body) = node.child_by_field_name("body") {
                node = body;
                continue;
            }
            let biggest = named.iter().copied().max_by_key(|child| rows(*child))?;
            if rows(biggest) * 5 >= rows(node) * 4 {
                node = biggest;
                continue;
            }
            return (named.len() > 1).then_some(named);
        }
        None
    }

    /// Declarations in order, each pulled up to the comments and attributes
    /// leading it; long ones opened into their members.
    fn units(&self, nodes: &[Node<'s>]) -> Vec<Unit> {
        let mut units: Vec<Unit> = Vec::new();
        let mut leading: Option<usize> = None;
        let mut last_function: Option<&str> = None;
        for &node in nodes {
            if self.lead(node) {
                leading.get_or_insert(node.start_position().row);
                continue;
            }
            let start = leading.take().unwrap_or(node.start_position().row);
            let end = node.end_position().row;
            let function = elixir_function_name(self.text(node));
            // Another clause of the function before it.
            if let Some(last) = units
                .last_mut()
                .filter(|_| function.is_some() && function == last_function)
            {
                last.end = end;
                last.filled = self.filled(last.start, end);
                continue;
            }
            last_function = function;
            let opened = (end - node.start_position().row + 1 > LONG_LINES)
                .then(|| self.members(node))
                .flatten()
                .map(|members| self.units(&members))
                .filter(|inner| inner.len() > 1);
            match opened {
                Some(mut inner) => {
                    inner[0].start = start;
                    let last = inner.len() - 1;
                    inner[last].end = end;
                    for unit in [0, last] {
                        inner[unit].filled = self.filled(inner[unit].start, inner[unit].end);
                    }
                    units.extend(inner);
                }
                None => units.push(Unit {
                    start,
                    end,
                    family: self.family(node),
                    filled: self.filled(start, end),
                }),
            }
        }
        units
    }

    /// Blocks from grouped units: each runs to the line before the next,
    /// the first from the top of the file, without trailing blank lines.
    fn blocks(&self, groups: &[Unit]) -> Vec<LineSpan> {
        let total = self.lines.len();
        if self.filled(0, total.saturating_sub(1)) == 0 {
            return Vec::new();
        }
        let starts: Vec<usize> = std::iter::once(0)
            .chain(groups.iter().skip(1).map(|group| group.start))
            .collect();
        let ends = starts.iter().skip(1).copied().chain([total]);
        starts
            .iter()
            .zip(ends)
            .filter_map(|(&start, end)| {
                let end = (start..end)
                    .rev()
                    .find(|&row| !self.lines[row].trim().is_empty())?;
                Some(LineSpan {
                    start: start as u32 + 1,
                    end: end as u32 + 1,
                })
            })
            .collect()
    }
}

/// Merge neighbours of one family while either is short (imports always),
/// within [`MAX_LINES`]; then a short block goes with the one after it, or
/// with the one before at the end of the file.
fn group(units: Vec<Unit>) -> Vec<Unit> {
    let short = |unit: &Unit| unit.filled < MIN_LINES;
    let mut groups: Vec<Unit> = Vec::new();
    for unit in units {
        match groups.last_mut() {
            Some(last)
                if last.family == unit.family
                    && (last.family == "import" || short(last) || short(&unit))
                    && unit.end - last.start < MAX_LINES =>
            {
                last.end = unit.end;
                last.filled += unit.filled;
            }
            _ => groups.push(unit),
        }
    }
    let mut merged: Vec<Unit> = Vec::new();
    let mut preamble: Option<Unit> = None;
    for mut unit in groups {
        if let Some(before) = preamble.take() {
            unit.start = before.start;
            unit.filled += before.filled;
        }
        if short(&unit) {
            preamble = Some(unit);
        } else {
            merged.push(unit);
        }
    }
    if let Some(rest) = preamble {
        match merged.last_mut() {
            Some(last) => {
                last.end = rest.end;
                last.filled += rest.filled;
            }
            None => merged.push(rest),
        }
    }
    merged
}
