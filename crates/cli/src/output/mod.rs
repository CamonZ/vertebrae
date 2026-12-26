use crate::commands::list::TaskSummary;
use std::collections::HashMap;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use vertebrae_core::TaskRunSummary;

const MAX_TITLE_WIDTH: usize = 30;
const MAX_TAGS_WIDTH: usize = 20;

fn display_width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

fn truncate(s: &str, max_width: usize) -> String {
    if display_width(s) <= max_width {
        return s.to_string();
    }

    let suffix = if max_width > 3 { "..." } else { "" };
    let budget = max_width - suffix.len();
    let mut end = 0;

    for (index, grapheme) in s.grapheme_indices(true) {
        let next = index + grapheme.len();
        if display_width(&s[..next]) > budget {
            break;
        }
        end = next;
    }

    format!("{}{}", &s[..end], suffix)
}

fn format_workflow_position_display(task: &TaskSummary) -> String {
    match (&task.workflow_name, &task.step_name) {
        (Some(wf), Some(step)) => format!("{wf}:{step}"),
        _ => "unassigned".to_string(),
    }
}

pub fn format_task_run_brief(run: &TaskRunSummary) -> String {
    format!(
        "{} taskRun={} maxConcurrency={} latestStep={}",
        run.status,
        run.id,
        run.max_concurrency
            .map_or_else(|| "null".to_string(), |value| value.to_string()),
        run.latest_step_execution_id
            .map_or_else(|| "none".to_string(), |id| id.to_string())
    )
}

fn format_run_state_display(task: &TaskSummary) -> String {
    task.run_state.as_deref().unwrap_or("idle").to_string()
}

fn task_table_row(task: &TaskSummary, show_keys: bool) -> Vec<String> {
    let mut row = Vec::with_capacity(if show_keys { 9 } else { 8 });
    row.push(task.id.clone());
    if show_keys {
        row.push(task.key.clone().unwrap_or_else(|| "-".to_string()));
    }
    row.push(task.level.clone());
    row.push(format_workflow_position_display(task));
    row.push(format_run_state_display(task));
    row.push(task.priority.clone().unwrap_or_else(|| "-".to_string()));
    row.push(truncate(&task.title, MAX_TITLE_WIDTH));
    row.push(truncate(&format_tags(&task.tags), MAX_TAGS_WIDTH));
    row.push(format_archived_status(task.archived).to_string());
    row
}

pub fn format_task_table(tasks: &[TaskSummary]) -> String {
    if tasks.is_empty() {
        return "No tasks found.".to_string();
    }

    let show_keys = tasks.iter().any(|task| task.key.is_some());
    let headers: &[&str] = if show_keys {
        &[
            "ID", "Key", "Level", "Workflow", "Run", "Priority", "Title", "Tags", "[A]",
        ]
    } else {
        &[
            "ID", "Level", "Workflow", "Run", "Priority", "Title", "Tags", "[A]",
        ]
    };

    let rows: Vec<Vec<String>> = tasks
        .iter()
        .map(|task| task_table_row(task, show_keys))
        .collect();

    let widths: Vec<usize> = (0..headers.len())
        .map(|column| {
            rows.iter()
                .map(|row| display_width(&row[column]))
                .max()
                .unwrap_or(0)
                .max(display_width(headers[column]))
        })
        .collect();

    let mut output = String::new();
    let mut write_row = |cells: &[&str]| {
        for (column, cell) in cells.iter().enumerate() {
            if column > 0 {
                output.push_str("  ");
            }
            output.push_str(cell);
            output.push_str(&" ".repeat(widths[column] - display_width(cell)));
        }
        output.push('\n');
    };

    write_row(headers);
    let separator: Vec<String> = widths.iter().map(|width| "-".repeat(*width)).collect();
    let separator_refs: Vec<&str> = separator.iter().map(String::as_str).collect();
    write_row(&separator_refs);
    for row in &rows {
        let cell_refs: Vec<&str> = row.iter().map(String::as_str).collect();
        write_row(&cell_refs);
    }

    output.pop();
    output
}

struct TreeRenderer<'a> {
    tasks: HashMap<&'a str, &'a TaskSummary>,
    children: HashMap<&'a str, Vec<&'a str>>,
    key_width: usize,
}

struct TreeNodePrefix<'a> {
    prefix: &'a str,
    is_last: bool,
    is_root: bool,
}

impl<'a> TreeRenderer<'a> {
    fn new(tasks: &'a [TaskSummary], parent_map: &'a HashMap<String, String>) -> Self {
        let task_map: HashMap<&str, &TaskSummary> =
            tasks.iter().map(|t| (t.id.as_str(), t)).collect();
        let mut children: HashMap<&str, Vec<&str>> = HashMap::new();

        for (child_id, parent_id) in parent_map {
            if task_map.contains_key(child_id.as_str()) && task_map.contains_key(parent_id.as_str())
            {
                children
                    .entry(parent_id.as_str())
                    .or_default()
                    .push(child_id.as_str());
            }
        }

        for list in children.values_mut() {
            sort_ids_by_level(list, &task_map);
        }

        let key_width = tasks
            .iter()
            .filter_map(|t| t.key.as_deref())
            .map(display_width)
            .max()
            .unwrap_or(0);

        Self {
            tasks: task_map,
            children,
            key_width,
        }
    }

    fn render(&self, output: &mut String, task_id: &str, pos: TreeNodePrefix<'_>) {
        let Some(task) = self.tasks.get(task_id) else {
            return;
        };

        let connector = if pos.is_root {
            ""
        } else if pos.is_last {
            "`-- "
        } else {
            "|-- "
        };

        let level = format!("{:8}", task.level);
        let workflow = format!("{:14}", format_workflow_position_display(task));
        let run = format!("{:10}", format_run_state_display(task));
        let title = truncate(&task.title, MAX_TITLE_WIDTH);
        let archived = if task.archived { " [A]" } else { "" };

        if self.key_width > 0 {
            let key = task.key.as_deref().unwrap_or("-");
            let key_pad = " ".repeat(self.key_width - display_width(key));
            output.push_str(&format!(
                "{}{connector}{:<8} {key}{key_pad} {level} {workflow} {run} {title}{archived}\n",
                pos.prefix, task.id
            ));
        } else {
            output.push_str(&format!(
                "{}{connector}{:<8} {level} {workflow} {run} {title}{archived}\n",
                pos.prefix, task.id
            ));
        }

        let child_prefix = if pos.is_root {
            String::new()
        } else if pos.is_last {
            format!("{}    ", pos.prefix)
        } else {
            format!("{}|   ", pos.prefix)
        };

        if let Some(children) = self.children.get(task_id) {
            for (i, child_id) in children.iter().enumerate() {
                self.render(
                    output,
                    child_id,
                    TreeNodePrefix {
                        prefix: &child_prefix,
                        is_last: i == children.len() - 1,
                        is_root: false,
                    },
                );
            }
        }
    }
}

fn sort_ids_by_level(ids: &mut [&str], tasks: &HashMap<&str, &TaskSummary>) {
    ids.sort_by(|a, b| {
        let level_a = tasks.get(a).map_or(3, |t| level_priority(&t.level));
        let level_b = tasks.get(b).map_or(3, |t| level_priority(&t.level));
        level_a.cmp(&level_b).then_with(|| a.cmp(b))
    });
}

pub fn format_task_tree(tasks: &[TaskSummary], parent_map: &HashMap<String, String>) -> String {
    if tasks.is_empty() {
        return "No tasks found.".to_string();
    }

    let renderer = TreeRenderer::new(tasks, parent_map);
    let mut root_ids: Vec<&str> = tasks
        .iter()
        .filter(|t| {
            parent_map
                .get(&t.id)
                .is_none_or(|parent_id| !renderer.tasks.contains_key(parent_id.as_str()))
        })
        .map(|t| t.id.as_str())
        .collect();
    sort_ids_by_level(&mut root_ids, &renderer.tasks);

    let mut output = String::new();
    for (i, root_id) in root_ids.iter().enumerate() {
        renderer.render(
            &mut output,
            root_id,
            TreeNodePrefix {
                prefix: "",
                is_last: i == root_ids.len() - 1,
                is_root: true,
            },
        );
    }

    if output.ends_with('\n') {
        output.pop();
    }

    output
}

fn level_priority(level: &str) -> u8 {
    match level {
        "epic" => 0,
        "ticket" => 1,
        "task" => 2,
        _ => 3,
    }
}

fn format_archived_status(archived: bool) -> &'static str {
    if archived { "[A]" } else { "" }
}

fn format_tags(tags: &[String]) -> String {
    if tags.is_empty() {
        "-".to_string()
    } else {
        tags.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(id: &str, level: &str, title: &str) -> TaskSummary {
        TaskSummary {
            id: id.to_string(),
            number: None,
            key: None,
            title: title.to_string(),
            level: level.to_string(),
            workflow_name: Some("default".to_string()),
            step_name: Some("in_progress".to_string()),
            run_state: None,
            active_task_run_id: None,
            latest_step_execution_id: None,
            priority: None,
            tags: vec![],
            archived: false,
            parent_id: None,
        }
    }

    #[test]
    fn truncate_preserves_width_and_grapheme_bounds() {
        let long = "a".repeat(60);
        let samples = [
            "",
            "hello",
            "hello world",
            long.as_str(),
            "cafe\u{0301}🚀日本語",
        ];
        for sample in samples {
            for max_width in 0..=35 {
                let out = truncate(sample, max_width);
                assert!(
                    display_width(&out) <= max_width,
                    "truncate({sample:?}, {max_width}) = {out:?} exceeded width"
                );
                if display_width(sample) <= max_width {
                    assert_eq!(out, sample);
                } else if max_width > 3 {
                    assert!(out.ends_with("..."));
                }
            }
        }
        assert_eq!(truncate("hello world", 8), "hello...");
        assert_eq!(truncate("hello", 3), "hel");
    }

    #[test]
    fn format_task_table_invariants() {
        assert_eq!(format_task_table(&[]), "No tasks found.");

        let mut t1 = summary(
            "a1b2c3",
            "epic",
            "This is a very long task title that should be truncated",
        );
        t1.priority = Some("high".to_string());
        t1.tags = vec![
            "backend".to_string(),
            "api".to_string(),
            "v2".to_string(),
            "extra-long-tag".to_string(),
        ];
        t1.archived = true;

        let t2 = summary("d4e5f6", "task", "Plain");
        let table = format_task_table(&[t1, t2]);
        let lines: Vec<&str> = table.lines().collect();

        assert_eq!(lines.len(), 4);
        assert_eq!(
            lines[0].split_whitespace().collect::<Vec<_>>(),
            vec![
                "ID", "Level", "Workflow", "Run", "Priority", "Title", "Tags", "[A]"
            ]
        );
        assert!(lines[1].chars().all(|c| c == '-' || c == ' '));

        let expected_width = display_width(lines[0]);
        for line in &lines {
            assert_eq!(display_width(line), expected_width);
        }

        assert!(lines[2].contains("This is a very long task ti..."));
        assert!(!table.contains("that should be truncated"));
        assert!(lines[2].contains("[A]"));
        assert!(!lines[3].contains("[A]"));
        assert!(lines[3].contains(" - "));
    }

    #[test]
    fn format_task_tree_hierarchy_ordering_and_orphans() {
        assert_eq!(format_task_tree(&[], &HashMap::new()), "No tasks found.");

        let mut archived = summary("t2", "task", "Archived Task");
        archived.archived = true;

        let tasks = vec![
            summary("t1", "task", "First Task"),
            archived,
            summary("e1", "epic", "Root Epic"),
            summary("k1", "ticket", "Child Ticket"),
            summary("o1", "task", "Orphan With Missing Parent"),
        ];
        let parent_map = HashMap::from([
            ("k1".to_string(), "e1".to_string()),
            ("t1".to_string(), "k1".to_string()),
            ("t2".to_string(), "k1".to_string()),
            ("o1".to_string(), "missing-parent".to_string()),
        ]);

        let tree = format_task_tree(&tasks, &parent_map);
        let lines: Vec<&str> = tree.lines().collect();

        assert_eq!(lines.len(), tasks.len());
        assert!(lines[0].starts_with("e1"));
        assert!(lines[1].starts_with("`-- k1"));
        assert!(lines[2].starts_with("    |-- t1"));
        assert!(lines[3].starts_with("    `-- t2"));
        assert!(lines[3].contains("[A]"));
        assert!(lines[4].starts_with("o1"));

        assert_eq!(
            ["epic", "ticket", "task", "unknown"].map(level_priority),
            [0, 1, 2, 3]
        );
        assert_eq!(format_tags(&[]), "-");
        assert_eq!(format_tags(&["a".into(), "b".into()]), "a, b");
        assert_eq!(
            (format_archived_status(true), format_archived_status(false)),
            ("[A]", "")
        );
    }

    #[test]
    fn format_task_table_and_tree_show_keys_when_present_and_omit_when_null() {
        let mut keyed = summary("a1b2c3d4", "ticket", "Keyed task");
        keyed.number = Some(12);
        keyed.key = Some("VTB-12".to_string());
        let unkeyed = summary("d4e5f600", "task", "Unkeyed task");

        // All unkeyed omits the Key column completely.
        let unkeyed_table = format_task_table(&[unkeyed.clone()]);
        assert!(!unkeyed_table.lines().next().unwrap().contains("Key"));

        // Keyed table includes Key column while keeping canonical ID column.
        let keyed_table = format_task_table(&[keyed.clone(), unkeyed.clone()]);
        let lines: Vec<&str> = keyed_table.lines().collect();
        assert_eq!(
            lines[0].split_whitespace().collect::<Vec<_>>(),
            vec![
                "ID", "Key", "Level", "Workflow", "Run", "Priority", "Title", "Tags", "[A]"
            ]
        );
        assert!(lines[2].contains("a1b2c3d4") && lines[2].contains("VTB-12"));
        assert!(lines[3].contains("d4e5f600"));

        // Tree renders key alongside canonical UUID when present.
        let parent_map = HashMap::from([("d4e5f600".to_string(), "a1b2c3d4".to_string())]);
        let tree = format_task_tree(&[keyed, unkeyed], &parent_map);
        let tree_lines: Vec<&str> = tree.lines().collect();
        assert!(tree_lines[0].contains("a1b2c3d4") && tree_lines[0].contains("VTB-12"));
        assert!(tree_lines[1].starts_with("`-- d4e5f600"));
    }
}

#[cfg(test)]
mod unicode_tests;
