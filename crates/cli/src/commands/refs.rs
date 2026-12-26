//! Refs command for listing code references of a task
//!
//! Implements the `vtb refs` command to display all code references for a task,
//! sorted by file path and then line number.

use clap::Args;
use serde::Serialize;
use vertebrae_core::CodeRef;
use vertebrae_core::ServiceError;
use vertebrae_sacrum_client::GraphqlClient;

/// List all code references for a task
#[derive(Debug, Args)]
pub struct RefsCommand {
    /// Task ID to list code references for (full UUID, 8-character short ID, or task key like VTB-12; case-insensitive)
    #[arg(required = true, value_parser = crate::commands::parse_task_id("task ID"))]
    pub id: String,
}

/// Result of the refs command execution
#[derive(Debug, Serialize)]
pub struct RefsResult {
    /// The task ID
    pub id: String,
    /// The task title
    pub title: String,
    /// The code references found
    pub refs: Vec<CodeRef>,
}

impl RefsResult {
    fn column_widths(&self) -> (usize, usize, usize) {
        let file = self
            .refs
            .iter()
            .map(|r| r.path.len())
            .max()
            .unwrap_or(4)
            .max(4);
        let lines = self
            .refs
            .iter()
            .map(|r| format_lines(r.line_start, r.line_end).len())
            .max()
            .unwrap_or(5)
            .max(5);
        let name = self
            .refs
            .iter()
            .filter_map(|r| r.name.as_ref().map(String::len))
            .max()
            .unwrap_or(4)
            .max(4);
        (file, lines, name)
    }
}

impl std::fmt::Display for RefsResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.refs.is_empty() {
            return write!(f, "No code references defined");
        }

        writeln!(f, "Code references for: {} \"{}\"", self.id, self.title)?;
        writeln!(f, "{}", "\u{2550}".repeat(60))?;
        writeln!(f)?;

        let (file_width, lines_width, name_width) = self.column_widths();

        writeln!(
            f,
            "{:<file_width$}  {:<lines_width$}  {:<name_width$}  Description",
            "File", "Lines", "Name",
        )?;
        writeln!(
            f,
            "{}  {}  {}  {}",
            "\u{2500}".repeat(file_width),
            "\u{2500}".repeat(lines_width),
            "\u{2500}".repeat(name_width),
            "\u{2500}".repeat(23)
        )?;

        for code_ref in &self.refs {
            let lines = format_lines(code_ref.line_start, code_ref.line_end);
            let name = code_ref.name.as_deref().unwrap_or("-");
            let description = code_ref.description.as_deref().unwrap_or("");
            writeln!(
                f,
                "{:<file_width$}  {:<lines_width$}  {:<name_width$}  {description}",
                code_ref.path, lines, name,
            )?;
        }

        Ok(())
    }
}

/// Format line numbers for display
fn format_lines(line_start: Option<u32>, line_end: Option<u32>) -> String {
    match (line_start, line_end) {
        (Some(start), Some(end)) => format!("L{}-{}", start, end),
        (Some(line), None) => format!("L{}", line),
        _ => "-".to_string(),
    }
}

impl RefsCommand {
    /// Execute the refs command.
    ///
    /// Fetches all code references for a task, sorted by file path
    /// and then line number.
    ///
    /// # Errors
    ///
    /// Returns `ServiceError` if:
    /// - The task with the given ID does not exist
    /// - Service operations fail
    pub async fn execute(&self, services: &GraphqlClient) -> Result<RefsResult, ServiceError> {
        let id = self.id.to_lowercase();
        let task = services
            .get_task(crate::commands::id(&id)?)
            .await
            .map_err(|_e| ServiceError::task_not_found(&self.id))?;

        let mut refs = task.code_refs;
        refs.sort_by(|a, b| {
            a.path
                .cmp(&b.path)
                .then_with(|| a.line_start.unwrap_or(0).cmp(&b.line_start.unwrap_or(0)))
        });

        Ok(RefsResult {
            id,
            title: task.title,
            refs,
        })
    }
}
