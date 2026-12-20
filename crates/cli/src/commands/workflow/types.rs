//! Shared display types for workflow commands

use serde::Serialize;
use std::collections::HashMap;
use vertebrae_core::StructuredInferenceConfig;

/// A summary of a workflow for display in the list
#[derive(Debug, Clone, Serialize)]
pub struct WorkflowSummary {
    /// The workflow ID
    pub id: String,
    /// Workflow name
    pub name: String,
    /// Optional description
    pub description: Option<String>,
    /// Number of steps in the workflow
    pub step_count: usize,
}

impl std::fmt::Display for WorkflowSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let desc = self
            .description
            .as_ref()
            .map(|d| format!(" - {}", d))
            .unwrap_or_default();
        write!(
            f,
            "{} - {} ({} steps){}",
            self.id, self.name, self.step_count, desc
        )
    }
}

/// Display information for a workflow step
#[derive(Debug, Clone, Serialize)]
pub struct StepDisplayInfo {
    /// Step ID
    pub id: Option<String>,
    /// Step name
    pub name: String,
    /// Agent model
    pub model: Option<String>,
    /// Step order (0-based)
    pub order: i32,
    /// Prompt sent to the agent
    pub prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structured_inference: Option<StructuredInferenceConfig>,
}

/// Detailed view of a workflow with all steps
#[derive(Debug, Serialize)]
pub struct WorkflowDetail {
    /// The workflow ID
    pub id: String,
    /// Workflow name
    pub name: String,
    /// Optional description
    pub description: Option<String>,
    /// Whether this is the default workflow for new tasks
    pub is_default: bool,
    /// Optional kanban column
    pub kanban_column: Option<String>,
    /// Optional factory name used to group related workflows
    pub factory_name: Option<String>,
    /// Ordered list of workflow steps
    pub steps: Vec<StepDisplayInfo>,
    /// Additional metadata as key-value pairs
    pub metadata: HashMap<String, String>,
    /// Creation timestamp
    pub created_at: Option<String>,
    /// Last update timestamp
    pub updated_at: Option<String>,
}

impl WorkflowDetail {
    fn fmt_steps(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "Steps ({} total)", self.steps.len())?;
        writeln!(f, "{}", "-".repeat(40))?;

        if self.steps.is_empty() {
            writeln!(f, "(no steps defined)")?;
            return writeln!(f);
        }

        let mut sorted_steps = self.steps.clone();
        sorted_steps.sort_by_key(|s| s.order);

        for step in &sorted_steps {
            let model_display = step.model.as_deref().unwrap_or("default");
            writeln!(
                f,
                "{}. {} (model: {})",
                step.order + 1,
                step.name,
                model_display
            )?;
            if let Some(ref prompt) = step.prompt {
                writeln!(f, "   Prompt: {}", prompt)?;
            }
            if let Some(ref config) = step.structured_inference {
                let json = |value: Option<&serde_json::Value>| {
                    value.map_or_else(|| "(none)".to_string(), ToString::to_string)
                };
                writeln!(
                    f,
                    "   Provider: {}",
                    config.provider.as_deref().unwrap_or("(none)")
                )?;
                writeln!(f, "   State: {}", json(config.state.as_ref()))?;
                writeln!(f, "   Questions: {}", json(config.questions.as_ref()))?;
            }
        }

        writeln!(f)
    }
}

impl std::fmt::Display for WorkflowDetail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "Workflow: {} - {}", self.id, self.name)?;
        writeln!(f, "{}", "=".repeat(60))?;
        writeln!(f)?;

        if let Some(ref description) = self.description {
            writeln!(f, "Description")?;
            writeln!(f, "{}", "-".repeat(40))?;
            writeln!(f, "{}", description)?;
            writeln!(f)?;
        }

        writeln!(f, "Default: {}", if self.is_default { "Yes" } else { "No" })?;
        if let Some(ref kanban_column) = self.kanban_column {
            writeln!(f, "Kanban Column: {}", kanban_column)?;
        }
        if let Some(ref factory_name) = self.factory_name {
            writeln!(f, "Factory Name: {}", factory_name)?;
        }
        writeln!(f)?;

        self.fmt_steps(f)?;

        if !self.metadata.is_empty() {
            writeln!(f, "Metadata")?;
            writeln!(f, "{}", "-".repeat(40))?;
            for (key, value) in &self.metadata {
                writeln!(f, "  {}: {}", key, value)?;
            }
            writeln!(f)?;
        }

        if self.created_at.is_some() || self.updated_at.is_some() {
            writeln!(f, "Timestamps")?;
            writeln!(f, "{}", "-".repeat(40))?;
            if let Some(ref created) = self.created_at {
                writeln!(f, "Created:  {}", format_timestamp(Some(created)))?;
            }
            if let Some(ref updated) = self.updated_at {
                writeln!(f, "Updated:  {}", format_timestamp(Some(updated)))?;
            }
        }

        Ok(())
    }
}

/// Format a timestamp for readable display
pub fn format_timestamp(ts: Option<&String>) -> String {
    match ts {
        Some(s) => {
            // Try to parse and format nicely, otherwise return as-is
            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
                dt.format("%Y-%m-%d %H:%M").to_string()
            } else {
                // Try parsing SurrealDB format
                s.replace('T', " ").replace('Z', "")
            }
        }
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_step(order: i32, name: &str) -> StepDisplayInfo {
        StepDisplayInfo {
            id: Some(format!("step-{order}")),
            name: name.to_string(),
            order,
            model: None,
            prompt: None,
            structured_inference: None,
        }
    }

    #[test]
    fn workflow_summary_and_timestamp_formatting() {
        let with_desc = WorkflowSummary {
            id: "wf1".into(),
            name: "Dev".into(),
            description: Some("Standard flow".into()),
            step_count: 3,
        };
        assert_eq!(with_desc.to_string(), "wf1 - Dev (3 steps) - Standard flow");

        let bare = WorkflowSummary {
            id: "wf2".into(),
            name: "Single".into(),
            description: None,
            step_count: 1,
        };
        assert_eq!(bare.to_string(), "wf2 - Single (1 steps)");

        assert_eq!(
            format_timestamp(Some(&"2026-01-15T10:30:00Z".into())),
            "2026-01-15 10:30"
        );
        assert_eq!(
            format_timestamp(Some(&"2026-01-15T10:30:00+02:00".into())),
            "2026-01-15 10:30"
        );
        assert_eq!(
            format_timestamp(Some(&"2026-01-15T10:30:00".into())),
            "2026-01-15 10:30:00"
        );
        assert_eq!(format_timestamp(None), "");
    }

    #[test]
    fn workflow_detail_display_and_json_contract() {
        let mut s1 = sample_step(1, "Second");
        s1.model = Some("opus".into());
        s1.prompt = Some("Ship it".into());

        let mut s0 = sample_step(0, "First");
        s0.structured_inference = Some(StructuredInferenceConfig {
            version: vertebrae_core::STEP_CONFIG_VERSION,
            provider: Some("sys1".into()),
            model: None,
            state: Some(serde_json::json!({"k": 1})),
            questions: Some(serde_json::json!({"q": {"type": "noul"}})),
        });

        let detail = WorkflowDetail {
            id: "wf-1".into(),
            name: "Pipeline".into(),
            description: Some("Desc".into()),
            is_default: true,
            kanban_column: Some("doing".into()),
            factory_name: Some("Factory A".into()),
            steps: vec![s1, s0],
            metadata: [("env".into(), "prod".into())].into_iter().collect(),
            created_at: Some("2026-01-15T10:30:00Z".into()),
            updated_at: Some("2026-01-16T11:45:00Z".into()),
        };

        let rendered = detail.to_string();
        assert!(rendered.contains("Workflow: wf-1 - Pipeline"));
        assert!(rendered.contains("Default: Yes"));
        assert!(rendered.contains("Kanban Column: doing"));
        assert!(rendered.contains("Factory Name: Factory A"));
        assert!(rendered.find("1. First").unwrap() < rendered.find("2. Second").unwrap());
        assert!(rendered.contains("Prompt: Ship it"));
        assert!(rendered.contains("Provider: sys1"));
        assert!(rendered.contains("env: prod"));
        assert!(rendered.contains("Created:  2026-01-15 10:30"));

        let json = serde_json::to_value(&detail).unwrap();
        assert_eq!(json["steps"][0]["id"], "step-1");

        let empty = WorkflowDetail {
            id: "wf-2".into(),
            name: "Empty".into(),
            description: None,
            is_default: false,
            kanban_column: None,
            factory_name: None,
            steps: vec![],
            metadata: Default::default(),
            created_at: None,
            updated_at: None,
        };
        let empty_str = empty.to_string();
        assert!(empty_str.contains("Default: No"));
        assert!(empty_str.contains("(no steps defined)"));
        assert!(!empty_str.contains("Timestamps"));
    }
}
