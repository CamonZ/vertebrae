//! Code blocks: the invariants a hunk walk relies on, and the grouping a
//! reader expects, over generated Rust files; a few TypeScript examples.

use hegel::generators as gs;
use hegel::TestCase;
use vertebrae_syntax::code_blocks::{code_blocks, LONG_LINES, MIN_LINES};
use vertebrae_syntax::semantic::LineSpan;

fn spans(blocks: &[LineSpan]) -> Vec<[u32; 2]> {
    blocks.iter().map(|span| [span.start, span.end]).collect()
}

fn cut(path: &str, source: &str) -> Vec<[u32; 2]> {
    spans(&code_blocks(path, source).expect("cut"))
}

#[test]
fn only_known_languages_are_cut() {
    for path in [
        "notes.md",
        "run.sh",
        "tool.cjs",
        "types.mts",
        "stub.pyi",
        "Main.RS",
    ] {
        assert_eq!(code_blocks(path, "fn main() {}\n"), None, "{path}");
    }
    assert!(code_blocks("src/main.rs", "fn main() {}\n").is_some());
}

#[test]
fn blank_sources_have_no_blocks() {
    assert_eq!(code_blocks("empty.rs", ""), Some(vec![]));
    assert_eq!(code_blocks("blank.py", "\n\n   \n"), Some(vec![]));
}

#[test]
fn imports_stay_together_whatever_their_size() {
    let source = "\
import { a } from \"a\";
import {
  b,
  c,
  d,
  e,
} from \"b\";
import {
  f,
  g,
  h,
  i,
} from \"c\";

export function run(): number {
  const x = a + b;
  const y = c + d;
  const z = e + f;
  const w = g + h;
  return x + y + z + w + i;
}
";
    assert_eq!(cut("run.ts", source), vec![[1, 13], [15, 21]]);
}

#[test]
fn short_declarations_lead_into_the_next_not_onto_the_last() {
    let source = "\
function report(values: number[]): string {
  const total = values.reduce((sum, value) => sum + value, 0);
  const mean = total / values.length;
  const spread = Math.max(...values) - Math.min(...values);
  const lines = [`total ${total}`, `mean ${mean}`];
  lines.push(`spread ${spread}`);
  return lines.join(\"\\n\");
}

const seen = new Map<string, number>();
let stopped = false;
type Rule = string;
const settle = (rule: Rule) => {
  if (stopped) return;
  seen.set(rule, (seen.get(rule) ?? 0) + 1);
  const count = seen.get(rule) ?? 0;
  if (count > 10) stopped = true;
  console.log(rule, count);
};
";
    assert_eq!(cut("settle.ts", source), vec![[1, 8], [10, 19]]);
}

#[test]
fn a_long_exported_function_stays_whole() {
    let mut source = String::from("/** Sum it all. */\nexport function total(): number {\n");
    for index in 0..2 * LONG_LINES {
        source.push_str(&format!("  const value{index} = {index};\n"));
    }
    source.push_str("  return 0;\n}\n");
    let blocks = cut("total.ts", &source);
    assert_eq!(blocks.len(), 1, "{blocks:?}");
    assert_eq!(blocks[0][0], 1, "{blocks:?}");
    let lines = source.lines().count() as u32;
    assert_eq!(blocks.last().unwrap()[1], lines, "{blocks:?}");
}

/// A generated top-level item and the 1-based lines it occupies.
struct Item {
    start: u32,
    /// Where the declaration itself starts, after its doc comment and attribute.
    declaration: u32,
    end: u32,
    family: &'static str,
}

/// A Rust file of functions, constants and impl blocks with doc comments,
/// attributes and blank lines between them.
fn rust_file(tc: &TestCase) -> (String, Vec<Item>) {
    let mut lines: Vec<String> = Vec::new();
    let mut items = Vec::new();
    for index in 0..tc.draw(gs::integers::<usize>().min_value(0).max_value(12)) {
        for _ in 0..tc.draw(gs::integers::<usize>().min_value(0).max_value(2)) {
            lines.push(String::new());
        }
        let start = lines.len() as u32 + 1;
        if tc.draw(gs::booleans()) {
            lines.push(format!("/// Item {index}."));
        }
        if tc.draw(gs::booleans()) {
            lines.push("#[inline]".into());
        }
        let declaration = lines.len() as u32 + 1;
        let family = match tc.draw(gs::integers::<u8>().min_value(0).max_value(3)) {
            0 => {
                lines.push(format!("const VALUE_{index}: u32 = {index};"));
                "value"
            }
            1 => {
                let methods = tc.draw(gs::integers::<usize>().min_value(1).max_value(50));
                lines.push(format!("impl Item{index} {{"));
                for method in 0..methods {
                    lines.push(format!("    fn method_{method}(&self) -> u32 {{"));
                    lines.push(format!("        {method}"));
                    lines.push("    }".into());
                }
                lines.push("}".into());
                "impl"
            }
            _ => {
                let size = tc.draw(gs::integers::<usize>().min_value(1).max_value(200));
                lines.push(format!("fn function_{index}() {{"));
                for line in 0..size {
                    lines.push(format!("    let value_{line} = {line};"));
                }
                lines.push("}".into());
                "function"
            }
        };
        items.push(Item {
            start,
            declaration,
            end: lines.len() as u32,
            family,
        });
    }
    let mut source = lines.join("\n");
    if tc.draw(gs::booleans()) {
        source.push('\n');
    }
    (source, items)
}

/// Every non-blank line is in exactly one block and blocks run in order
/// without overlap or trailing blank lines. A top-level declaration no
/// longer than [`LONG_LINES`] is never cut inside, a much longer impl always
/// is. Within a block, declarations after the first long one are of its
/// family, except short ones at the end of the file.
#[hegel::test]
fn blocks_partition_the_code_and_group_like_with_like(tc: TestCase) {
    let (source, items) = rust_file(&tc);
    let blocks = code_blocks("generated.rs", &source).expect("a Rust file is cut");
    let lines: Vec<&str> = source.lines().collect();
    let blank = |number: u32| lines[number as usize - 1].trim().is_empty();

    for pair in blocks.windows(2) {
        assert!(pair[0].end < pair[1].start, "{blocks:?}");
    }
    for span in &blocks {
        assert!(1 <= span.start && span.start <= span.end, "{span:?}");
        assert!(span.end as usize <= lines.len(), "{span:?}");
        assert!(!blank(span.end), "{span:?} ends on a blank line");
    }
    for number in 1..=lines.len() as u32 {
        let holders = blocks.iter().filter(|span| span.contains(number)).count();
        assert!(
            holders == usize::from(!blank(number)) || (blank(number) && holders == 1),
            "line {number} is in {holders} blocks: {blocks:?}"
        );
    }

    let cut_inside = |item: &Item| {
        blocks
            .iter()
            .any(|span| item.start < span.start && span.start <= item.end)
    };
    for item in &items {
        let size = (item.end - item.declaration + 1) as usize;
        if size <= LONG_LINES || item.family == "function" {
            assert!(
                !cut_inside(item),
                "{:?} cut: {blocks:?}",
                (item.start, item.end)
            );
        }
        if size > 2 * LONG_LINES && item.family == "impl" {
            assert!(
                cut_inside(item),
                "{:?} whole: {blocks:?}",
                (item.start, item.end)
            );
        }
    }

    let short = |item: &Item| {
        (item.start..=item.end)
            .filter(|&number| !blank(number))
            .count()
            < MIN_LINES
    };
    for (index, span) in blocks.iter().enumerate() {
        let whole: Vec<&Item> = items
            .iter()
            .filter(|item| span.contains(item.start) && !cut_inside(item))
            .collect();
        let Some(first_long) = whole.iter().position(|item| !short(item)) else {
            continue;
        };
        let family = whole[first_long].family;
        let last_block = index == blocks.len() - 1;
        for item in &whole[first_long + 1..] {
            assert!(
                item.family == family || (last_block && short(item)),
                "{family} block {span:?} holds a {} at {}: {blocks:?}",
                item.family,
                item.start
            );
        }
    }
}
