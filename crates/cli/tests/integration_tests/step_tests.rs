//! Integration tests for the `step` command
//!
//! Tests step subcommands including create, list, show, update, and delete operations.

use super::mock::mock_services;
use crate::mock::id as tid;
use vertebrae_cli::commands::step::*;
use vertebrae_cli::commands::{Command, CommandResult};
use vertebrae_core::CreateWorkflowOptions;
use vertebrae_core::{StepId, WorkflowId};

// ============================================================================
// Step creation tests
// ============================================================================

#[cfg(test)]
mod step_create_tests {
    use super::*;

    #[tokio::test]
    async fn test_create_basic_step() {
        let services = mock_services();

        // Create workflow first
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        // Create step
        let cmd = StepAddCommand {
            name: "Review".to_string(),
            workflow: workflow_id.to_string(),
            harness: Some(CliHarness::Claude),

            ..Default::default()
        };

        let result = cmd.execute(services.steps()).await.unwrap();

        assert!(result.contains("Created step:"));
    }

    #[tokio::test]
    async fn test_create_update_and_clear_persistence_options() {
        let services = mock_services();
        let workflow_id = services
            .workflows()
            .create_workflow(CreateWorkflowOptions::new("Default", vec![]))
            .await
            .unwrap();

        let persistence = r#"{"artifact":{"logical_name":"step_result"}}"#;
        let add = StepAddCommand {
            name: "Persisted".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("persisted-step")),
            harness: Some(CliHarness::Claude),
            output_schema: Some(r#"{"type":"object"}"#.to_string()),
            persistence_options: Some(persistence.to_string()),

            ..Default::default()
        };
        add.execute(services.steps()).await.unwrap();
        assert_eq!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("persisted-step"))
                .await
                .unwrap()
                .unwrap()
                .persistence_options,
            Some(serde_json::json!({ "artifact": { "logical_name": "step_result" } }))
        );

        StepUpdateCommand {
            id: vertebrae_core::fixture_id("persisted-step"),
            persistence_options: Some(
                r#"{"artifact":{"logical_name":"latest_result"}}"#.to_string(),
            ),

            ..Default::default()
        }
        .execute(services.steps())
        .await
        .unwrap();
        assert_eq!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("persisted-step"))
                .await
                .unwrap()
                .unwrap()
                .persistence_options,
            Some(serde_json::json!({ "artifact": { "logical_name": "latest_result" } }))
        );

        StepUpdateCommand {
            id: vertebrae_core::fixture_id("persisted-step"),
            clear_persistence_options: true,

            ..Default::default()
        }
        .execute(services.steps())
        .await
        .unwrap();
        assert!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("persisted-step"))
                .await
                .unwrap()
                .unwrap()
                .persistence_options
                .is_none()
        );
    }

    #[tokio::test]
    async fn test_create_finish_step_is_terminal_by_type() {
        let services = mock_services();
        let workflow_id = services
            .workflows()
            .create_workflow(CreateWorkflowOptions::new("Default", vec![]))
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Finish".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("finish-step")),
            harness: Some(CliHarness::Claude),
            step_type: CliStepType::Finish,

            ..Default::default()
        };

        cmd.execute(services.steps()).await.unwrap();
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("finish-step"))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(step.step_type(), vertebrae_core::StepType::Finish);
        assert!(step.prompt().map(str::to_string).is_none());
        assert!(step.transitions_to.is_empty());
    }

    #[tokio::test]
    async fn test_create_finish_step_rejects_prompt_and_transitions() {
        let services = mock_services();
        let workflow_id = services
            .workflows()
            .create_workflow(CreateWorkflowOptions::new("Default", vec![]))
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Invalid Finish".to_string(),
            workflow: workflow_id.to_string(),
            id: Some("invalid-finish".to_string()),
            harness: Some(CliHarness::Claude),
            prompt: Some("This must not run".to_string()),
            transitions_to: vec![vertebrae_core::fixture_id("next-step")],
            step_type: CliStepType::Finish,

            ..Default::default()
        };

        let error = cmd.execute(services.steps()).await.unwrap_err();
        assert!(error.to_string().contains("Finish steps"));
    }

    #[tokio::test]
    async fn test_create_step_with_id() {
        let services = mock_services();

        // Create workflow
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        // Create step with custom ID
        let cmd = StepAddCommand {
            name: "Review".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("review-step")),
            harness: Some(CliHarness::Claude),

            ..Default::default()
        };

        let result = cmd.execute(services.steps()).await.unwrap();

        assert!(result.contains(&vertebrae_core::fixture_id("review-step")));

        // Verify step exists
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("review-step"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(step.name, "Review");
        assert_eq!(step.workflow_id, workflow_id);
    }

    #[tokio::test]
    async fn test_create_step_with_goal() {
        let services = mock_services();

        // Create workflow
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        // Create step with goal
        let cmd = StepAddCommand {
            name: "Code Review".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("code-review")),
            harness: Some(CliHarness::Claude),
            goal: Some("Review code for quality and best practices".to_string()),

            ..Default::default()
        };

        cmd.execute(services.steps()).await.unwrap();

        // Verify goal is set
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("code-review"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step.goal,
            Some("Review code for quality and best practices".to_string())
        );
    }

    #[tokio::test]
    async fn test_create_step_with_order() {
        let services = mock_services();

        // Create workflow
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        // Create step with specific order
        let cmd = StepAddCommand {
            name: "Deploy".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("deploy")),
            harness: Some(CliHarness::Claude),
            order: 5,

            ..Default::default()
        };

        cmd.execute(services.steps()).await.unwrap();

        // Verify order is set
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("deploy"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(step.order, 5);
    }

    #[tokio::test]
    async fn test_create_finish_step() {
        let services = mock_services();

        // Create workflow
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        // Create finish step
        let cmd = StepAddCommand {
            name: "Complete".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("complete")),
            harness: Some(CliHarness::Claude),
            step_type: CliStepType::Finish,

            ..Default::default()
        };

        cmd.execute(services.steps()).await.unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("complete"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(step.step_type(), vertebrae_core::StepType::Finish);
    }

    #[tokio::test]
    async fn test_create_step_with_agents() {
        let services = mock_services();

        // Create workflow
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        // Create step with agents
        let cmd = StepAddCommand {
            name: "Analysis".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("analysis")),
            harness: Some(CliHarness::Claude),
            agent: vec![
                ".claude/agents/reviewer.md".to_string(),
                ".claude/agents/analyzer.md".to_string(),
            ],

            ..Default::default()
        };

        cmd.execute(services.steps()).await.unwrap();

        // Verify agents are set
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("analysis"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(step.agents().len(), 2);
        assert!(
            step.agents()
                .contains(&".claude/agents/reviewer.md".to_string())
        );
        assert!(
            step.agents()
                .contains(&".claude/agents/analyzer.md".to_string())
        );
    }

    #[tokio::test]
    async fn test_create_step_with_skills() {
        let services = mock_services();

        // Create workflow
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        // Create step with skills
        let cmd = StepAddCommand {
            name: "Testing".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("testing")),
            harness: Some(CliHarness::Claude),
            skill: vec!["test-writing".to_string(), "debugging".to_string()],

            ..Default::default()
        };

        cmd.execute(services.steps()).await.unwrap();

        // Verify skills are set
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("testing"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(step.skills().len(), 2);
        assert!(step.skills().contains(&"test-writing".to_string()));
        assert!(step.skills().contains(&"debugging".to_string()));
    }

    #[tokio::test]
    async fn test_create_step_with_transitions() {
        let services = mock_services();

        // Create workflow
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        // Create step with transitions
        let cmd = StepAddCommand {
            name: "Decision".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("decision")),
            harness: Some(CliHarness::Claude),
            transitions_to: vec![
                vertebrae_core::fixture_id("approved"),
                vertebrae_core::fixture_id("rejected"),
                vertebrae_core::fixture_id("needs_revision"),
            ],

            ..Default::default()
        };

        cmd.execute(services.steps()).await.unwrap();

        // Verify transitions are set
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("decision"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(step.transitions_to.len(), 3);
        assert!(
            step.transitions_to
                .contains(&vertebrae_core::Id::fixture("approved"))
        );
        assert!(
            step.transitions_to
                .contains(&vertebrae_core::Id::fixture("rejected"))
        );
        assert!(
            step.transitions_to
                .contains(&vertebrae_core::Id::fixture("needs_revision"))
        );
    }

    #[tokio::test]
    async fn test_create_step_with_model_legacy() {
        let services = mock_services();

        // Create workflow
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        // Create step with legacy model field
        let cmd = StepAddCommand {
            name: "LegacyStep".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("legacy-step")),
            harness: Some(CliHarness::Claude),
            model: Some("sonnet".to_string()),

            ..Default::default()
        };

        cmd.execute(services.steps()).await.unwrap();

        // Verify model is in agent config
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("legacy-step"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step.agent_config().unwrap().model,
            Some("sonnet".to_string())
        );
    }
}

// ============================================================================
// Step list tests
// ============================================================================

#[cfg(test)]
mod step_list_tests {
    use super::*;

    #[tokio::test]
    async fn test_list_steps_for_workflow() {
        let services = mock_services();

        // Create workflow
        let workflow_options = CreateWorkflowOptions::new("Pipeline", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        // Create steps
        for i in 0..3 {
            let cmd = StepAddCommand {
                name: format!("Step {}", i + 1),
                workflow: workflow_id.to_string(),
                id: Some(vertebrae_core::fixture_id(&format!("step-{}", i))),
                harness: Some(CliHarness::Claude),
                order: i,
                step_type: if i == 2 {
                    CliStepType::Finish
                } else {
                    CliStepType::LlmInference
                },

                ..Default::default()
            };
            cmd.execute(services.steps()).await.unwrap();
        }

        // List steps
        let cmd = StepListCommand {
            workflow: workflow_id.to_string(),
        };
        let result = cmd.execute(services.steps()).await.unwrap();

        // Verify output contains steps
        assert!(result.contains("Steps for workflow"));
        assert!(result.contains(&format!(
            "1. Step 1 (id: {}, type: llm_inference, harness: claude, model: default)",
            vertebrae_core::fixture_id("step-0")
        )));
        assert!(result.contains(&format!(
            "2. Step 2 (id: {}, type: llm_inference, harness: claude, model: default)",
            vertebrae_core::fixture_id("step-1")
        )));
        assert!(result.contains(&format!(
            "3. Step 3 (id: {}, type: finish, harness: claude)",
            vertebrae_core::fixture_id("step-2")
        )));
    }

    #[tokio::test]
    async fn test_list_steps_json_outputs_raw_steps() {
        let services = mock_services();

        let workflow_options = CreateWorkflowOptions::new("Pipeline", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Review".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("review-step")),
            harness: Some(CliHarness::Claude),
            goal: Some("Review implementation".to_string()),
            model: Some("sonnet".to_string()),

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        let command = Command::Step(StepCommand::List(StepListCommand {
            workflow: workflow_id.to_string(),
        }));
        let result = command.execute_json(&services).await.unwrap();

        let CommandResult::Json(json) = result else {
            panic!("step list --json should return JSON output");
        };
        let steps = json
            .as_array()
            .expect("step list --json should return an array");

        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0]["id"], vertebrae_core::fixture_id("review-step"));
        assert_eq!(steps[0]["name"], "Review");
        assert_eq!(steps[0]["workflow_id"], workflow_id.to_string());
        assert_eq!(steps[0]["goal"], "Review implementation");
        assert_eq!(steps[0]["step_type"], "llm_inference");
        assert_eq!(steps[0]["config"]["agent_config"]["model"], "sonnet");
    }

    #[tokio::test]
    async fn test_list_steps_empty_workflow() {
        let services = mock_services();

        // Create empty workflow
        let workflow_options = CreateWorkflowOptions::new("Empty", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        // List steps
        let cmd = StepListCommand {
            workflow: workflow_id.to_string(),
        };
        let result = cmd.execute(services.steps()).await.unwrap();

        // Verify empty message
        assert!(result.contains("No steps found"));
    }

    #[tokio::test]
    async fn test_list_steps_case_insensitive() {
        let services = mock_services();

        // Create workflow
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        // Create step
        let cmd = StepAddCommand {
            name: "MyStep".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("mystep")),
            harness: Some(CliHarness::Claude),

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        // List with uppercase workflow ID
        let cmd = StepListCommand {
            workflow: workflow_id.to_string().to_uppercase(),
        };
        let result = cmd.execute(services.steps()).await.unwrap();

        // Should still find the step
        assert!(result.contains("MyStep"));
    }
}

// ============================================================================
// Step show tests
// ============================================================================

#[cfg(test)]
mod step_show_tests {
    use super::*;

    #[tokio::test]
    async fn show_execute_definition_preserves_script_and_schema() {
        let services = mock_services();
        let config = serde_json::json!({
            "version": 1,
            "script": "execution.previous_output.quantity * 12",
            "output_schema": {"type": "number"}
        });
        let step = vertebrae_core::Step::new("Transform", vertebrae_core::Id::fixture("wf-1"))
            .with_config(
                vertebrae_core::StepConfig::from_value(
                    &vertebrae_core::StepType::Execute,
                    config.clone(),
                )
                .unwrap()
                .unwrap(),
            );
        services
            .steps()
            .create_step_with_id(vertebrae_core::Id::fixture("transform"), &step)
            .await
            .unwrap();
        let shown = StepShowCommand {
            id: vertebrae_core::fixture_id("transform"),
        }
        .execute(services.steps())
        .await
        .unwrap();
        assert!(shown.contains("Step Type:     execute"), "{shown}");
        assert!(shown.contains("Harness:       (none)"), "{shown}");
        assert!(
            shown.contains("Script:        execution.previous_output.quantity * 12"),
            "{shown}"
        );
        assert!(!shown.contains("Context:"), "{shown}");
        assert!(!shown.contains("Input:"), "{shown}");
        assert!(
            shown.contains("Output Schema: {\n  \"type\": \"number\"\n}"),
            "{shown}"
        );
        let json = Command::Step(StepCommand::Show(StepShowCommand {
            id: vertebrae_core::fixture_id("transform"),
        }))
        .execute_json(&services)
        .await
        .unwrap();
        let CommandResult::Json(json) = json else {
            panic!("step show --json should return the execute definition");
        };
        assert_eq!(json["step_type"], "execute");
        let mut expected = config;
        expected["context"] = serde_json::Value::Null;
        assert_eq!(json["config"], expected);
        assert!(json.get("harness").is_none());
    }

    #[tokio::test]
    async fn test_show_step_basic() {
        let services = mock_services();

        // Create workflow and step
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Review".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("review")),
            harness: Some(CliHarness::Claude),
            goal: Some("Review code quality".to_string()),
            order: 1,
            transitions_to: vec![
                vertebrae_core::fixture_id("approved"),
                vertebrae_core::fixture_id("rejected"),
            ],

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        // Show step
        let show_cmd = StepShowCommand {
            id: vertebrae_core::fixture_id("review"),
        };
        let result = show_cmd.execute(services.steps()).await.unwrap();

        // Verify output
        assert!(result.contains(&format!(
            "Step: {} - Review",
            vertebrae_core::fixture_id("review")
        )));
        assert!(result.contains("Workflow:"));
        assert!(result.contains("Goal:          Review code quality"));
        assert!(result.contains("Order:         1"));
        assert!(result.contains(&format!(
            "Transitions:   {}, {}",
            vertebrae_core::fixture_id("approved"),
            vertebrae_core::fixture_id("rejected")
        )));
    }

    #[tokio::test]
    async fn test_show_step_with_agents_and_skills() {
        let services = mock_services();

        // Create workflow and step
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Analysis".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("analysis")),
            harness: Some(CliHarness::Claude),
            agent: vec![".claude/agents/reviewer.md".to_string()],
            skill: vec!["code-review".to_string(), "lint".to_string()],
            model: Some("opus".to_string()),

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        // Show step
        let show_cmd = StepShowCommand {
            id: vertebrae_core::fixture_id("analysis"),
        };
        let result = show_cmd.execute(services.steps()).await.unwrap();

        // Verify agents and skills are shown
        assert!(result.contains("Agents:        .claude/agents/reviewer.md"));
        assert!(result.contains("Skills:        code-review, lint"));
        assert!(result.contains("Model:         opus"));
    }

    #[tokio::test]
    async fn test_show_finish_step() {
        let services = mock_services();

        // Create workflow and finish step
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Complete".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("complete")),
            harness: Some(CliHarness::Claude),
            order: 10,
            step_type: CliStepType::Finish,

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        // Show step
        let show_cmd = StepShowCommand {
            id: vertebrae_core::fixture_id("complete"),
        };
        let result = show_cmd.execute(services.steps()).await.unwrap();

        assert!(result.contains("Step Type:     finish"));
    }

    #[tokio::test]
    async fn test_show_nonexistent_step() {
        let services = mock_services();

        let cmd = StepShowCommand {
            id: vertebrae_core::fixture_id("nonexistent"),
        };
        let result = cmd.execute(services.steps()).await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_show_step_case_insensitive() {
        let services = mock_services();

        // Create workflow and step
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "MyStep".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("mystep")),
            harness: Some(CliHarness::Claude),

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        // Show with uppercase
        let show_cmd = StepShowCommand {
            id: vertebrae_core::fixture_id("mystep").to_uppercase(),
        };
        let result = show_cmd.execute(services.steps()).await.unwrap();

        assert!(result.contains("MyStep"));
    }

    #[tokio::test]
    async fn test_show_step_json_outputs_structured_human_input_step() {
        let services = mock_services();

        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Ask human".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("human-gate")),
            harness: Some(CliHarness::Claude),
            goal: Some("Collect reviewer decision".to_string()),
            order: 2,
            step_type: CliStepType::HumanInput,
            persistence_options: Some(
                r#"{"artifact":{"logical_name":"human-result"}}"#.to_string(),
            ),

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        let command = Command::Step(StepCommand::Show(StepShowCommand {
            id: vertebrae_core::fixture_id("human-gate"),
        }));
        let result = command.execute_json(&services).await.unwrap();

        let CommandResult::Json(json) = result else {
            panic!("step show --json should return JSON output");
        };

        assert!(
            json.get("output").is_none(),
            "step show --json should not wrap human-readable output"
        );
        assert_eq!(json["id"], vertebrae_core::fixture_id("human-gate"));
        assert_eq!(json["name"], "Ask human");
        assert_eq!(json["workflow_id"], workflow_id.to_string());
        assert_eq!(json["goal"], "Collect reviewer decision");
        assert_eq!(json["order"], 2);
        assert_eq!(json["step_type"], "human_input");
        assert_eq!(
            json["config"],
            serde_json::json!({
                "version": 2,
                "role": null,
                "question": null,
                "artifact": null,
                "output_schema": null
            })
        );
        assert_eq!(
            json["persistence_options"],
            serde_json::json!({ "artifact": { "logical_name": "human-result" } })
        );
    }
}

// ============================================================================
// Step update tests
// ============================================================================

#[cfg(test)]
mod step_update_tests {
    use super::*;

    #[tokio::test]
    async fn test_update_step_name() {
        let services = mock_services();

        // Create workflow and step
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Original".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("step1")),
            harness: Some(CliHarness::Claude),

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        // Update name
        let update_cmd = StepUpdateCommand {
            id: vertebrae_core::fixture_id("step1"),
            name: Some("Updated".to_string()),

            ..Default::default()
        };

        let result = update_cmd.execute(services.steps()).await.unwrap();

        assert!(result.contains(&format!(
            "Updated step: {}",
            vertebrae_core::fixture_id("step1")
        )));
    }

    #[tokio::test]
    async fn test_finish_step_rejects_config_flags() {
        let services = mock_services();
        let workflow_id = services
            .workflows()
            .create_workflow(CreateWorkflowOptions::new("Default", vec![]))
            .await
            .unwrap();

        let mut add = StepAddCommand {
            name: "Done".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("done")),
            harness: Some(CliHarness::Claude),
            prompt: Some("Run this".to_string()),
            step_type: CliStepType::Finish,

            ..Default::default()
        };
        let error = add.execute(services.steps()).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("config: must be null for finish steps"),
            "{error}"
        );

        add.prompt = None;
        add.execute(services.steps()).await.unwrap();
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("done"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(step.config(), None);

        let mut update = super::route_config_tests::update_command("done");
        update.model = Some("opus".to_string());
        let error = update.execute(services.steps()).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("config: must be null for finish steps"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn test_update_step_goal() {
        let services = mock_services();

        // Create workflow and step
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Analysis".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("analysis")),
            harness: Some(CliHarness::Claude),
            goal: Some("Old goal".to_string()),

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        // Update goal
        let update_cmd = StepUpdateCommand {
            id: vertebrae_core::fixture_id("analysis"),
            goal: Some("New goal".to_string()),

            ..Default::default()
        };

        let result = update_cmd.execute(services.steps()).await.unwrap();

        assert!(result.contains("Updated step"));
    }

    #[tokio::test]
    async fn test_update_step_order_and_final() {
        let services = mock_services();

        // Create workflow and step
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Step".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("step")),
            harness: Some(CliHarness::Claude),

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        // Update order
        let update_cmd = StepUpdateCommand {
            id: vertebrae_core::fixture_id("step"),
            order: Some(5),

            ..Default::default()
        };

        let result = update_cmd.execute(services.steps()).await.unwrap();

        assert!(result.contains("Updated step"));
    }

    #[tokio::test]
    async fn test_update_step_add_agents() {
        let services = mock_services();

        // Create workflow and step
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Step".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("step")),
            harness: Some(CliHarness::Claude),

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        // Add agents
        let update_cmd = StepUpdateCommand {
            id: vertebrae_core::fixture_id("step"),
            agent: vec![".claude/agents/new.md".to_string()],

            ..Default::default()
        };

        let result = update_cmd.execute(services.steps()).await.unwrap();

        assert!(result.contains("Updated step"));

        // Verify agents were actually stored (kills !self.agent.is_empty() mutant)
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("step"))
            .await
            .unwrap()
            .unwrap();
        assert!(
            step.agents().contains(&".claude/agents/new.md".to_string()),
            "expected agent to be set after update, got: {:?}",
            step.agents()
        );
    }

    #[tokio::test]
    async fn test_update_step_clear_agents() {
        let services = mock_services();

        // Create workflow and step with agents
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Step".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("step")),
            harness: Some(CliHarness::Claude),
            agent: vec![".claude/agents/old.md".to_string()],

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        // Clear agents
        let update_cmd = StepUpdateCommand {
            id: vertebrae_core::fixture_id("step"),
            clear_agents: true,

            ..Default::default()
        };

        let result = update_cmd.execute(services.steps()).await.unwrap();

        assert!(result.contains("Updated step"));
    }

    #[tokio::test]
    async fn test_update_step_add_transitions() {
        let services = mock_services();

        // Create workflow and step
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Step".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("step")),
            harness: Some(CliHarness::Claude),

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        // Add transitions
        let update_cmd = StepUpdateCommand {
            id: vertebrae_core::fixture_id("step"),
            transitions_to: vec![
                vertebrae_core::fixture_id("next"),
                vertebrae_core::fixture_id("retry"),
            ],

            ..Default::default()
        };

        let result = update_cmd.execute(services.steps()).await.unwrap();

        assert!(result.contains("Updated step"));

        // Verify transitions were actually stored (kills !self.transitions_to.is_empty() mutant)
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("step"))
            .await
            .unwrap()
            .unwrap();
        assert!(
            step.transitions_to
                .contains(&vertebrae_core::Id::fixture("next")),
            "expected 'next' transition, got: {:?}",
            step.transitions_to
        );
        assert!(
            step.transitions_to
                .contains(&vertebrae_core::Id::fixture("retry")),
            "expected 'retry' transition, got: {:?}",
            step.transitions_to
        );
    }

    #[tokio::test]
    async fn test_update_step_clear_transitions() {
        let services = mock_services();

        // Create workflow and step with transitions
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Step".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("step")),
            harness: Some(CliHarness::Claude),
            transitions_to: vec![vertebrae_core::fixture_id("old")],

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        // Clear transitions
        let update_cmd = StepUpdateCommand {
            id: vertebrae_core::fixture_id("step"),
            clear_transitions: true,

            ..Default::default()
        };

        let result = update_cmd.execute(services.steps()).await.unwrap();

        assert!(result.contains("Updated step"));
    }

    #[tokio::test]
    async fn test_update_step_add_skills() {
        let services = mock_services();

        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Step".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("step")),
            harness: Some(CliHarness::Claude),

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        let update_cmd = StepUpdateCommand {
            id: vertebrae_core::fixture_id("step"),
            skill: vec!["code-review".to_string(), "testing".to_string()],

            ..Default::default()
        };

        let result = update_cmd.execute(services.steps()).await.unwrap();
        assert!(result.contains("Updated step"));

        // Verify skills were actually stored (kills !self.skill.is_empty() mutant)
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("step"))
            .await
            .unwrap()
            .unwrap();
        assert!(
            step.skills().contains(&"code-review".to_string()),
            "expected 'code-review' skill, got: {:?}",
            step.skills()
        );
        assert!(
            step.skills().contains(&"testing".to_string()),
            "expected 'testing' skill, got: {:?}",
            step.skills()
        );
    }
}

// ============================================================================
// Step dispatcher tests
// ============================================================================

#[cfg(test)]
mod step_dispatcher_tests {
    use super::*;
    use vertebrae_cli::commands::step::StepCommand;

    #[tokio::test]
    async fn test_step_command_dispatch_add() {
        let services = mock_services();

        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepCommand::Add(Box::new(StepAddCommand {
            name: "Dispatched".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("dispatched")),
            harness: Some(CliHarness::Claude),

            ..Default::default()
        }));

        // Call through the dispatcher, not the inner command directly
        let result = cmd.execute(&services).await.unwrap();
        assert!(
            result.starts_with("Created step:"),
            "expected 'Created step:' output, got: {}",
            result
        );
    }
}

// ============================================================================
// Step delete tests
// ============================================================================

#[cfg(test)]
mod step_delete_tests {
    use super::*;

    #[tokio::test]
    async fn test_delete_step() {
        let services = mock_services();

        // Create workflow and step
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "ToDelete".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("todelete")),
            harness: Some(CliHarness::Claude),

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        // Verify step exists
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("todelete"))
            .await
            .unwrap();
        assert!(step.is_some());

        // Delete step
        let delete_cmd = StepDeleteCommand {
            id: vertebrae_core::fixture_id("todelete"),
            force: true,
        };
        let result = delete_cmd.execute(services.steps()).await.unwrap();

        assert!(result.contains(&format!(
            "Deleted step: {}",
            vertebrae_core::fixture_id("todelete")
        )));

        // Verify step is deleted
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("todelete"))
            .await
            .unwrap();
        assert!(step.is_none());
    }

    #[tokio::test]
    async fn test_delete_nonexistent_step() {
        let services = mock_services();

        let delete_cmd = StepDeleteCommand {
            id: vertebrae_core::fixture_id("nonexistent"),
            force: true,
        };
        let result = delete_cmd.execute(services.steps()).await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_delete_with_force_flag() {
        let services = mock_services();

        // Create workflow and step
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Step".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("step")),
            harness: Some(CliHarness::Claude),

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        // Delete with force flag
        let delete_cmd = StepDeleteCommand {
            id: vertebrae_core::fixture_id("step"),
            force: true,
        };
        let result = delete_cmd.execute(services.steps()).await.unwrap();

        assert!(result.contains("Deleted step"));
    }

    #[tokio::test]
    async fn test_delete_case_insensitive() {
        let services = mock_services();

        // Create workflow and step
        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Step".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("mystep")),
            harness: Some(CliHarness::Claude),

            ..Default::default()
        };
        cmd.execute(services.steps()).await.unwrap();

        // Delete with uppercase ID
        let delete_cmd = StepDeleteCommand {
            id: vertebrae_core::fixture_id("mystep").to_uppercase(),
            force: true,
        };
        let result = delete_cmd.execute(services.steps()).await.unwrap();

        assert!(result.contains("Deleted step"));
    }
}

// ============================================================================
// Step prompt and agent_config tests
// ============================================================================

#[cfg(test)]
mod step_prompt_and_agent_config_tests {
    use super::*;

    #[tokio::test]
    async fn test_create_step_with_prompt() {
        let services = mock_services();

        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Review".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("review")),
            harness: Some(CliHarness::Claude),
            prompt: Some("Review the code for quality and best practices".to_string()),

            ..Default::default()
        };

        cmd.execute(services.steps()).await.unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("review"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step.prompt().map(str::to_string),
            Some("Review the code for quality and best practices".to_string())
        );
    }

    #[tokio::test]
    async fn test_create_step_with_agent_config_json() {
        let services = mock_services();

        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Deploy".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("deploy")),
            harness: Some(CliHarness::Claude),
            agent_config: Some(r#"{"model":"opus","max_budget_usd":5.0}"#.to_string()),

            ..Default::default()
        };

        cmd.execute(services.steps()).await.unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("deploy"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(step.agent_config().unwrap().model, Some("opus".to_string()));
        assert_eq!(step.agent_config().unwrap().max_budget_usd, Some(5.0));
    }

    #[tokio::test]
    async fn test_create_step_agent_config_and_model_override() {
        let services = mock_services();

        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        // --agent-config sets model to "sonnet", but --model overrides to "opus"
        let cmd = StepAddCommand {
            name: "Override".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("override")),
            harness: Some(CliHarness::Claude),
            agent_config: Some(r#"{"model":"sonnet","max_budget_usd":10.0}"#.to_string()),
            model: Some("opus".to_string()),

            ..Default::default()
        };

        cmd.execute(services.steps()).await.unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("override"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step.agent_config().unwrap().model,
            Some("opus".to_string()),
            "--model should override model from --agent-config"
        );
        assert_eq!(
            step.agent_config().unwrap().max_budget_usd,
            Some(10.0),
            "Other agent_config fields from JSON should be preserved"
        );
    }

    #[tokio::test]
    async fn test_create_step_invalid_agent_config_json() {
        let services = mock_services();

        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "Bad".to_string(),
            workflow: workflow_id.to_string(),
            harness: Some(CliHarness::Claude),
            agent_config: Some("not valid json".to_string()),

            ..Default::default()
        };

        let result = cmd.execute(services.steps()).await;
        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("--agent-config JSON"),
            "Error should mention --agent-config JSON, got: {}",
            err_msg
        );
    }

    #[tokio::test]
    async fn test_update_step_with_agent_config_json() {
        let services = mock_services();

        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let add_cmd = StepAddCommand {
            name: "Step".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("step")),
            harness: Some(CliHarness::Claude),
            model: Some("sonnet".to_string()),

            ..Default::default()
        };
        add_cmd.execute(services.steps()).await.unwrap();

        let update_cmd = StepUpdateCommand {
            id: vertebrae_core::fixture_id("step"),
            agent_config: Some(r#"{"model":"haiku","max_budget_usd":2.5}"#.to_string()),

            ..Default::default()
        };

        let result = update_cmd.execute(services.steps()).await.unwrap();
        assert!(result.contains(&format!(
            "Updated step: {}",
            vertebrae_core::fixture_id("step")
        )));
    }

    #[tokio::test]
    async fn test_update_step_agent_config_and_model_override() {
        let services = mock_services();

        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let add_cmd = StepAddCommand {
            name: "Step".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("step")),
            harness: Some(CliHarness::Claude),

            ..Default::default()
        };
        add_cmd.execute(services.steps()).await.unwrap();

        // --agent-config sets model to "sonnet", --model overrides to "opus"
        let update_cmd = StepUpdateCommand {
            id: vertebrae_core::fixture_id("step"),
            agent_config: Some(r#"{"model":"sonnet","max_budget_usd":3.0}"#.to_string()),
            model: Some("opus".to_string()),

            ..Default::default()
        };

        let result = update_cmd.execute(services.steps()).await.unwrap();
        assert!(result.contains(&format!(
            "Updated step: {}",
            vertebrae_core::fixture_id("step")
        )));
    }

    #[tokio::test]
    async fn test_update_step_invalid_agent_config_json() {
        let services = mock_services();

        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let add_cmd = StepAddCommand {
            name: "Step".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("step")),
            harness: Some(CliHarness::Claude),

            ..Default::default()
        };
        add_cmd.execute(services.steps()).await.unwrap();

        let update_cmd = StepUpdateCommand {
            id: vertebrae_core::fixture_id("step"),
            agent_config: Some("{bad json}".to_string()),

            ..Default::default()
        };

        let result = update_cmd.execute(services.steps()).await;
        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("--agent-config JSON"),
            "Error should mention --agent-config JSON, got: {}",
            err_msg
        );
    }

    #[tokio::test]
    async fn test_create_step_with_prompt_and_agent_config_together() {
        let services = mock_services();

        let workflow_options = CreateWorkflowOptions::new("Default", vec![]);
        let workflow_id = services
            .workflows()
            .create_workflow(workflow_options)
            .await
            .unwrap();

        let cmd = StepAddCommand {
            name: "FullStep".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("full")),
            harness: Some(CliHarness::Claude),
            goal: Some("Complete review".to_string()),
            prompt: Some("Analyze the codebase".to_string()),
            agent_config: Some(r#"{"model":"opus","max_budget_usd":15.0}"#.to_string()),
            order: 2,

            ..Default::default()
        };

        cmd.execute(services.steps()).await.unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("full"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step.prompt().map(str::to_string),
            Some("Analyze the codebase".to_string())
        );
        assert_eq!(step.goal, Some("Complete review".to_string()));
        assert_eq!(step.agent_config().unwrap().model, Some("opus".to_string()));
        assert_eq!(step.agent_config().unwrap().max_budget_usd, Some(15.0));
        assert_eq!(step.order, 2);
    }
}

// ============================================================================
// Provider selection tests
// ============================================================================

#[cfg(test)]
mod provider_tests {
    use super::*;
    use vertebrae_core::{AgentConfig, PermissionMode, ProviderId};

    fn harness_for(provider: Option<&ProviderId>) -> Option<CliHarness> {
        match provider?.builtin()?.harness() {
            vertebrae_core::StepHarness::Claude => Some(CliHarness::Claude),
            vertebrae_core::StepHarness::Codex => Some(CliHarness::Codex),
            vertebrae_core::StepHarness::Typesafe => Some(CliHarness::Typesafe),
            vertebrae_core::StepHarness::Acp => Some(CliHarness::Acp),
        }
    }

    fn add_cmd_with(
        name: &str,
        workflow_id: String,
        id: &str,
        agent_config: Option<String>,
        model: Option<String>,
        provider: Option<ProviderId>,
    ) -> StepAddCommand {
        let id = &vertebrae_core::fixture_id(id);
        let config_provider = agent_config
            .as_deref()
            .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
            .and_then(|config| config["provider"].as_str().map(ProviderId::parse))
            .and_then(Result::ok);
        StepAddCommand {
            name: name.to_string(),
            workflow: workflow_id,
            id: Some(id.to_string()),
            harness: Some(
                harness_for(provider.as_ref().or(config_provider.as_ref()))
                    .unwrap_or(CliHarness::Claude),
            ),
            agent_config,
            model,
            provider: provider.map(|provider| provider.to_string()),
            ..Default::default()
        }
    }

    fn update_cmd_with(
        id: &str,
        agent_config: Option<String>,
        model: Option<String>,
        provider: Option<ProviderId>,
    ) -> StepUpdateCommand {
        let id = &vertebrae_core::fixture_id(id);
        StepUpdateCommand {
            id: id.to_string(),
            harness: harness_for(provider.as_ref()),
            agent_config,
            model,
            provider: provider.map(|provider| provider.to_string()),
            ..Default::default()
        }
    }

    async fn mk_workflow() -> (vertebrae_core::VertebraeServices, String) {
        let services = mock_services();
        let workflow_id = services
            .workflows()
            .create_workflow(CreateWorkflowOptions::new("Default", vec![]))
            .await
            .unwrap();
        (services, workflow_id.to_string())
    }

    #[tokio::test]
    async fn harness_choices_round_trip_through_cli_create_update_list_and_show() {
        let (services, workflow_id) = mk_workflow().await;

        for (harness, wire) in [
            (CliHarness::Claude, "claude"),
            (CliHarness::Codex, "codex"),
            (CliHarness::Typesafe, "typesafe"),
            (CliHarness::Acp, "acp"),
        ] {
            let id = format!("step-{wire}");
            let mut add = add_cmd_with("Harness", workflow_id.clone(), &id, None, None, None);
            add.harness = Some(harness);
            add.execute(services.steps()).await.unwrap();

            let mut update = update_cmd_with(&id, None, None, None);
            update.harness = Some(harness);
            update.execute(services.steps()).await.unwrap();

            let shown = StepShowCommand {
                id: vertebrae_core::fixture_id(&id),
            }
            .execute(services.steps())
            .await
            .unwrap();
            assert!(shown.contains(&format!("Harness:       {wire}")), "{shown}");

            let listed = StepListCommand {
                workflow: workflow_id.clone(),
            }
            .execute(services.steps())
            .await
            .unwrap();
            assert!(listed.contains(&format!("harness: {wire}")), "{listed}");
        }
    }

    #[tokio::test]
    async fn add_overlay_preserves_unrelated_agent_config_fields() {
        let (services, workflow_id) = mk_workflow().await;

        let agent_config_json = r#"{
            "model": "sonnet",
            "system_prompt": "Be helpful",
            "permission_mode": "plan",
            "max_budget_usd": 7.5,
            "allowed_tools": ["bash", "read"]
        }"#;

        let cmd = add_cmd_with(
            "Step",
            workflow_id,
            "ovl-1",
            Some(agent_config_json.to_string()),
            Some("opus".to_string()),
            Some(ProviderId::anthropic()),
        );

        cmd.execute(services.steps()).await.unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("ovl-1"))
            .await
            .unwrap()
            .unwrap();
        let cfg: &AgentConfig = step.agent_config().unwrap();

        assert_eq!(cfg.model.as_deref(), Some("opus"));
        assert_eq!(cfg.provider, Some(ProviderId::anthropic()));
        assert_eq!(cfg.system_prompt.as_deref(), Some("Be helpful"));
        assert_eq!(cfg.permission_mode, Some(PermissionMode::Plan));
        assert_eq!(cfg.max_budget_usd, Some(7.5));
        assert_eq!(
            cfg.allowed_tools,
            vec!["bash".to_string(), "read".to_string()]
        );
    }

    #[tokio::test]
    async fn add_persists_openai_reasoning_effort() {
        let (services, workflow_id) = mk_workflow().await;

        let mut cmd = add_cmd_with(
            "Codex",
            workflow_id,
            "reason-1",
            None,
            Some("gpt-5.5".to_string()),
            Some(ProviderId::openai()),
        );
        cmd.reasoning_effort = Some(" HIGH ".to_string());

        cmd.execute(services.steps()).await.unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("reason-1"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step.agent_config().unwrap().provider,
            Some(ProviderId::openai())
        );
        assert_eq!(
            step.agent_config().unwrap().model.as_deref(),
            Some("gpt-5.5")
        );
        assert_eq!(
            step.agent_config().unwrap().reasoning_effort.as_deref(),
            Some("high")
        );
    }

    #[tokio::test]
    async fn add_persists_codex_model_provider_with_provider_scoped_model() {
        let (services, workflow_id) = mk_workflow().await;

        let mut cmd = add_cmd_with(
            "Codex",
            workflow_id,
            "codex-provider-1",
            None,
            Some("deepseek/deepseek-v4-flash".to_string()),
            Some(ProviderId::openai()),
        );
        cmd.codex_model_provider = Some(" OpenRouter ".to_string());

        cmd.execute(services.steps()).await.unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("codex-provider-1"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step.agent_config().unwrap().provider,
            Some(ProviderId::openai())
        );
        assert_eq!(
            step.agent_config().unwrap().model.as_deref(),
            Some("deepseek/deepseek-v4-flash")
        );
        assert_eq!(
            step.agent_config().unwrap().codex_model_provider.as_deref(),
            Some("openrouter")
        );
    }

    #[tokio::test]
    async fn add_rejects_invalid_reasoning_effort_before_persistence() {
        let (services, workflow_id) = mk_workflow().await;

        let mut cmd = add_cmd_with(
            "Bad",
            workflow_id,
            "bad-reason-1",
            None,
            Some("gpt-5.5".to_string()),
            Some(ProviderId::openai()),
        );
        cmd.reasoning_effort = Some("minimal".to_string());

        let err = cmd.execute(services.steps()).await.expect_err("must fail");
        let msg = err.to_string();
        assert!(msg.contains("minimal"), "got: {msg}");
        assert!(msg.contains("low"), "got: {msg}");
        assert!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("bad-reason-1"))
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn add_accepts_custom_provider_with_its_own_model_names() {
        let (services, workflow_id) = mk_workflow().await;
        let mut cmd = add_cmd_with(
            "Custom",
            workflow_id,
            "custom-1",
            None,
            Some("moonshotai/kimi-k2".to_string()),
            None,
        );
        cmd.provider = Some("OpenRouter".to_string());

        cmd.execute(services.steps()).await.unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("custom-1"))
            .await
            .unwrap()
            .unwrap();
        let cfg: &AgentConfig = step.agent_config().unwrap();
        assert_eq!(cfg.provider, Some(ProviderId::new("openrouter").unwrap()));
        assert_eq!(cfg.model.as_deref(), Some("moonshotai/kimi-k2"));
    }

    #[tokio::test]
    async fn add_rejects_invalid_provider_ids_and_custom_codex_model_provider() {
        let (services, workflow_id) = mk_workflow().await;
        let mut cmd = add_cmd_with("Bad", workflow_id.clone(), "custom-bad-1", None, None, None);
        cmd.provider = Some("open router".to_string());
        let err = cmd.execute(services.steps()).await.expect_err("must fail");
        assert!(err.to_string().contains("Invalid provider ID"), "{err}");

        let mut cmd = add_cmd_with("Bad", workflow_id, "custom-bad-2", None, None, None);
        cmd.provider = Some("local".to_string());
        cmd.codex_model_provider = Some("openrouter".to_string());
        let err = cmd.execute(services.steps()).await.expect_err("must fail");
        assert!(err.to_string().contains("codex_model_provider"), "{err}");
    }

    #[tokio::test]
    async fn add_applies_harness_rules_to_custom_provider_with_explicit_harness() {
        let (services, workflow_id) = mk_workflow().await;
        let mut cmd = add_cmd_with("Bad", workflow_id, "custom-bad-3", None, None, None);
        cmd.provider = Some("openrouter".to_string());
        cmd.harness = Some(CliHarness::Claude);
        cmd.reasoning_effort = Some("high".to_string());
        let err = cmd.execute(services.steps()).await.expect_err("must fail");
        assert!(err.to_string().contains("codex harness"), "{err}");
    }

    #[tokio::test]
    async fn add_rejects_builtin_provider_on_another_harness() {
        let (services, workflow_id) = mk_workflow().await;
        let mut cmd = add_cmd_with(
            "Mismatch",
            workflow_id,
            "mismatch-1",
            None,
            Some("opus".to_string()),
            Some(ProviderId::anthropic()),
        );
        cmd.harness = Some(CliHarness::Codex);
        let err = cmd.execute(services.steps()).await.expect_err("must fail");
        assert!(
            err.to_string()
                .contains("provider 'anthropic' runs on the claude harness"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn update_requires_harness_when_setting_provider() {
        let (services, workflow_id) = mk_workflow().await;
        add_cmd_with("Step", workflow_id, "needs-harness", None, None, None)
            .execute(services.steps())
            .await
            .unwrap();

        let mut flag = update_cmd_with("needs-harness", None, None, None);
        flag.provider = Some("openai".to_string());
        let err = flag.execute(services.steps()).await.expect_err("must fail");
        assert!(
            err.to_string()
                .contains("--harness is required when setting the provider"),
            "{err}"
        );

        let json = update_cmd_with(
            "needs-harness",
            Some(r#"{"provider":"openai"}"#.to_string()),
            None,
            None,
        );
        let err = json.execute(services.steps()).await.expect_err("must fail");
        assert!(err.to_string().contains("--harness is required"), "{err}");

        let mut with_harness = update_cmd_with("needs-harness", None, None, None);
        with_harness.provider = Some("openai".to_string());
        with_harness.harness = Some(CliHarness::Codex);
        with_harness.execute(services.steps()).await.unwrap();
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("needs-harness"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(step.harness, Some(vertebrae_core::StepHarness::Codex));
        assert_eq!(
            step.agent_config().unwrap().provider,
            Some(ProviderId::openai())
        );
    }

    #[tokio::test]
    async fn add_rejects_anthropic_reasoning_effort() {
        let (services, workflow_id) = mk_workflow().await;

        let mut cmd = add_cmd_with(
            "Bad",
            workflow_id,
            "bad-reason-2",
            None,
            Some("opus".to_string()),
            Some(ProviderId::anthropic()),
        );
        cmd.reasoning_effort = Some("high".to_string());

        let err = cmd.execute(services.steps()).await.expect_err("must fail");
        let msg = err.to_string();
        assert!(msg.contains("codex harness"), "got: {msg}");
        assert!(msg.contains("claude"), "got: {msg}");
        assert!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("bad-reason-2"))
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn update_provider_only_preserves_existing_agent_config() {
        let (services, workflow_id) = mk_workflow().await;

        let initial = r#"{
            "model": "claude-opus-4-5",
            "system_prompt": "Original prompt",
            "permission_mode": "auto",
            "max_budget_usd": 12.0,
            "allowed_tools": ["bash"]
        }"#;
        add_cmd_with(
            "S",
            workflow_id,
            "upd-1",
            Some(initial.to_string()),
            None,
            None,
        )
        .execute(services.steps())
        .await
        .unwrap();

        update_cmd_with("upd-1", None, None, Some(ProviderId::anthropic()))
            .execute(services.steps())
            .await
            .unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("upd-1"))
            .await
            .unwrap()
            .unwrap();
        let cfg = step.agent_config().unwrap();

        assert_eq!(cfg.provider, Some(ProviderId::anthropic()));
        assert_eq!(cfg.model.as_deref(), Some("claude-opus-4-5"));
        assert_eq!(cfg.system_prompt.as_deref(), Some("Original prompt"));
        assert_eq!(cfg.permission_mode, Some(PermissionMode::Auto));
        assert_eq!(cfg.max_budget_usd, Some(12.0));
        assert_eq!(cfg.allowed_tools, vec!["bash".to_string()]);
    }

    #[tokio::test]
    async fn update_reasoning_effort_preserves_existing_provider_and_model() {
        let (services, workflow_id) = mk_workflow().await;

        add_cmd_with(
            "Codex",
            workflow_id,
            "reason-upd-1",
            Some(r#"{"provider":"openai","model":"gpt-5.5"}"#.to_string()),
            None,
            None,
        )
        .execute(services.steps())
        .await
        .unwrap();

        let mut cmd = update_cmd_with("reason-upd-1", None, None, None);
        cmd.reasoning_effort = Some("xhigh".to_string());
        cmd.execute(services.steps()).await.unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("reason-upd-1"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step.agent_config().unwrap().provider,
            Some(ProviderId::openai())
        );
        assert_eq!(
            step.agent_config().unwrap().model.as_deref(),
            Some("gpt-5.5")
        );
        assert_eq!(
            step.agent_config().unwrap().reasoning_effort.as_deref(),
            Some("xhigh")
        );
    }

    #[tokio::test]
    async fn update_persists_codex_model_provider_and_provider_scoped_model() {
        let (services, workflow_id) = mk_workflow().await;

        add_cmd_with(
            "Codex",
            workflow_id,
            "codex-provider-upd-1",
            Some(r#"{"provider":"openai","model":"gpt-5.5"}"#.to_string()),
            None,
            None,
        )
        .execute(services.steps())
        .await
        .unwrap();

        let mut cmd = update_cmd_with(
            "codex-provider-upd-1",
            None,
            Some("glm-5.1".to_string()),
            Some(ProviderId::openai()),
        );
        cmd.codex_model_provider = Some("zai".to_string());
        cmd.execute(services.steps()).await.unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("codex-provider-upd-1"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step.agent_config().unwrap().provider,
            Some(ProviderId::openai())
        );
        assert_eq!(
            step.agent_config().unwrap().model.as_deref(),
            Some("glm-5.1")
        );
        assert_eq!(
            step.agent_config().unwrap().codex_model_provider.as_deref(),
            Some("zai")
        );
    }

    #[tokio::test]
    async fn update_normalizes_reasoning_effort() {
        let (services, workflow_id) = mk_workflow().await;

        add_cmd_with(
            "Codex",
            workflow_id,
            "reason-upd-2",
            Some(r#"{"provider":"openai","model":"gpt-5.5"}"#.to_string()),
            None,
            None,
        )
        .execute(services.steps())
        .await
        .unwrap();

        let mut cmd = update_cmd_with("reason-upd-2", None, None, None);
        cmd.reasoning_effort = Some(" HIGH ".to_string());
        cmd.execute(services.steps()).await.unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("reason-upd-2"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step.agent_config().unwrap().reasoning_effort.as_deref(),
            Some("high")
        );
    }

    #[tokio::test]
    async fn update_to_anthropic_clears_stale_reasoning_effort() {
        let (services, workflow_id) = mk_workflow().await;

        add_cmd_with(
            "Codex",
            workflow_id,
            "reason-upd-3",
            Some(
                r#"{"provider":"openai","model":"gpt-5.5","reasoning_effort":"high"}"#.to_string(),
            ),
            None,
            None,
        )
        .execute(services.steps())
        .await
        .unwrap();

        update_cmd_with(
            "reason-upd-3",
            None,
            Some("opus".to_string()),
            Some(ProviderId::anthropic()),
        )
        .execute(services.steps())
        .await
        .unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("reason-upd-3"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step.agent_config().unwrap().provider,
            Some(ProviderId::anthropic())
        );
        assert_eq!(step.agent_config().unwrap().model.as_deref(), Some("opus"));
        assert_eq!(step.agent_config().unwrap().reasoning_effort, None);
    }

    #[tokio::test]
    async fn update_model_only_preserves_existing_provider_and_fields() {
        let (services, workflow_id) = mk_workflow().await;

        let initial = r#"{
            "provider": "anthropic",
            "model": "sonnet",
            "system_prompt": "Stay focused",
            "max_budget_usd": 4.0
        }"#;
        add_cmd_with(
            "S",
            workflow_id,
            "upd-2",
            Some(initial.to_string()),
            None,
            None,
        )
        .execute(services.steps())
        .await
        .unwrap();

        update_cmd_with("upd-2", None, Some("opus".to_string()), None)
            .execute(services.steps())
            .await
            .unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("upd-2"))
            .await
            .unwrap()
            .unwrap();
        let cfg = step.agent_config().unwrap();

        assert_eq!(cfg.provider, Some(ProviderId::anthropic()));
        assert_eq!(cfg.model.as_deref(), Some("opus"));
        assert_eq!(cfg.system_prompt.as_deref(), Some("Stay focused"));
        assert_eq!(cfg.max_budget_usd, Some(4.0));
    }

    #[tokio::test]
    async fn add_rejects_openai_provider_with_claude_model() {
        let (services, workflow_id) = mk_workflow().await;

        let cmd = add_cmd_with(
            "Bad",
            workflow_id,
            "bad-1",
            None,
            Some("claude-opus".to_string()),
            Some(ProviderId::openai()),
        );

        let err = cmd.execute(services.steps()).await.expect_err("must fail");
        let msg = err.to_string();
        assert!(
            msg.contains("claude-opus"),
            "error should mention rejected model: {}",
            msg
        );
        assert!(
            msg.to_lowercase().contains("anthropic"),
            "error should suggest anthropic provider: {}",
            msg
        );
        assert!(
            msg.to_lowercase().contains("openai"),
            "error should mention requested provider: {}",
            msg
        );

        assert!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("bad-1"))
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn add_rejects_openai_provider_with_unknown_model() {
        let (services, workflow_id) = mk_workflow().await;

        let cmd = add_cmd_with(
            "Bad",
            workflow_id,
            "bad-2",
            None,
            Some("kimi2.6".to_string()),
            Some(ProviderId::openai()),
        );

        let err = cmd.execute(services.steps()).await.expect_err("must fail");
        let msg = err.to_string();
        assert!(
            msg.contains("kimi2.6"),
            "error should mention model: {}",
            msg
        );
        assert!(
            msg.contains("catalog"),
            "error should mention catalog: {}",
            msg
        );

        assert!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("bad-2"))
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn add_rejects_anthropic_provider_with_codex_model_provider() {
        let (services, workflow_id) = mk_workflow().await;

        let mut cmd = add_cmd_with(
            "Bad",
            workflow_id,
            "bad-codex-provider-1",
            None,
            Some("opus".to_string()),
            Some(ProviderId::anthropic()),
        );
        cmd.codex_model_provider = Some("openrouter".to_string());

        let err = cmd.execute(services.steps()).await.expect_err("must fail");
        let msg = err.to_string();
        assert!(msg.contains("openrouter"), "got: {msg}");
        assert!(msg.contains("openai"), "got: {msg}");
        assert!(msg.contains("anthropic"), "got: {msg}");
        assert!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("bad-codex-provider-1"))
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn add_rejects_codex_model_provider_without_openai_provider() {
        let (services, workflow_id) = mk_workflow().await;

        let mut cmd = add_cmd_with(
            "Bad",
            workflow_id,
            "bad-codex-provider-2",
            None,
            Some("deepseek/deepseek-v4-flash".to_string()),
            None,
        );
        cmd.codex_model_provider = Some("openrouter".to_string());

        let err = cmd.execute(services.steps()).await.expect_err("must fail");
        let msg = err.to_string();
        assert!(msg.contains("openrouter"), "got: {msg}");
        assert!(msg.contains("openai"), "got: {msg}");
        assert!(msg.contains("anthropic"), "got: {msg}");
        assert!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("bad-codex-provider-2"))
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn update_rejects_openai_provider_with_claude_model() {
        let (services, workflow_id) = mk_workflow().await;

        add_cmd_with(
            "S",
            workflow_id,
            "upd-bad-1",
            Some(r#"{"provider":"anthropic","model":"sonnet"}"#.to_string()),
            None,
            None,
        )
        .execute(services.steps())
        .await
        .unwrap();

        let err = update_cmd_with(
            "upd-bad-1",
            None,
            Some("claude-opus".to_string()),
            Some(ProviderId::openai()),
        )
        .execute(services.steps())
        .await
        .expect_err("must fail");
        let msg = err.to_string();
        assert!(msg.contains("claude-opus"));
        assert!(msg.to_lowercase().contains("openai"));

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("upd-bad-1"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step.agent_config().unwrap().provider,
            Some(ProviderId::anthropic())
        );
        assert_eq!(
            step.agent_config().unwrap().model.as_deref(),
            Some("sonnet")
        );
    }

    #[tokio::test]
    async fn add_accepts_unknown_model_via_full_agent_config_json() {
        let (services, workflow_id) = mk_workflow().await;

        let cmd = add_cmd_with(
            "Custom",
            workflow_id,
            "esc-1",
            Some(r#"{"model":"vendor-mystery-3"}"#.to_string()),
            None,
            None,
        );

        cmd.execute(services.steps()).await.unwrap();
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("esc-1"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step.agent_config().unwrap().model.as_deref(),
            Some("vendor-mystery-3")
        );
        assert_eq!(step.agent_config().unwrap().provider, None);
    }

    #[tokio::test]
    async fn add_accepts_matching_provider_and_model() {
        let (services, workflow_id) = mk_workflow().await;

        add_cmd_with(
            "OK",
            workflow_id.clone(),
            "ok-1",
            None,
            Some("gpt-4o".to_string()),
            Some(ProviderId::openai()),
        )
        .execute(services.steps())
        .await
        .unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("ok-1"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step.agent_config().unwrap().provider,
            Some(ProviderId::openai())
        );
        assert_eq!(
            step.agent_config().unwrap().model.as_deref(),
            Some("gpt-4o")
        );
    }
}

// ============================================================================
// Deterministic route configuration tests
// ============================================================================

#[cfg(test)]
mod route_config_tests {
    use super::*;
    use vertebrae_core::StepType;

    fn route_config() -> serde_json::Value {
        serde_json::json!({
            "version": 1,
            "rules": [
                {
                    "id": "result-rule",
                    "when": {"kind": "result", "step_id": "source", "path": "$.decision"},
                    "then": {"kind": "step", "step_id": "approved"}
                },
                {
                    "id": "level-tag-visit-rule",
                    "when": {
                        "all": [
                            {"kind": "level", "value": "task"},
                            {"kind": "tag", "value": "urgent"},
                            {"kind": "visit_count", "step_id": "router", "value": 2}
                        ]
                    },
                    "then": {
                        "kind": "workflow_step",
                        "workflow_id": "workflow-b",
                        "step_id": "review"
                    }
                }
            ],
            "future": {"nested": ["preserve", 3, false, null]}
        })
    }

    fn add_command(workflow: &str, id: &str, route_config: Option<String>) -> StepAddCommand {
        let id = &vertebrae_core::fixture_id(id);
        StepAddCommand {
            name: "Router".to_string(),
            workflow: workflow.to_string(),
            id: Some(id.to_string()),
            harness: Some(CliHarness::Claude),
            step_type: CliStepType::Route,
            route_config,
            ..Default::default()
        }
    }

    pub(super) fn update_command(id: &str) -> StepUpdateCommand {
        let id = &vertebrae_core::fixture_id(id);
        StepUpdateCommand {
            id: id.to_string(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn route_config_can_be_drafted_set_replaced_and_cleared_exactly() {
        let services = mock_services();
        let workflow_id = services
            .workflows()
            .create_workflow(CreateWorkflowOptions::new("Routes", vec![]))
            .await
            .unwrap();

        add_command(&workflow_id.to_string(), "router", None)
            .execute(services.steps())
            .await
            .unwrap();
        assert_eq!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("router"))
                .await
                .unwrap()
                .unwrap()
                .route_config()
                .cloned(),
            None
        );

        let first = route_config();
        let mut update = update_command("router");
        update.route_config = Some(first.to_string());
        update.execute(services.steps()).await.unwrap();
        assert_eq!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("router"))
                .await
                .unwrap()
                .unwrap()
                .route_config()
                .cloned(),
            Some(first.clone())
        );

        let replacement = serde_json::json!({
            "version": 2,
            "rules": [{"future_rule": {"array": [1, true, null]}}]
        });
        let mut update = update_command("router");
        update.route_config = Some(replacement.to_string());
        update.execute(services.steps()).await.unwrap();
        assert_eq!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("router"))
                .await
                .unwrap()
                .unwrap()
                .route_config()
                .cloned(),
            Some(replacement)
        );

        let mut update = update_command("router");
        update.clear_route_config = true;
        update.execute(services.steps()).await.unwrap();
        assert_eq!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("router"))
                .await
                .unwrap()
                .unwrap()
                .route_config()
                .cloned(),
            None
        );
    }

    #[tokio::test]
    async fn route_reads_show_only_route_config_and_reject_prompt_writes() {
        let services = mock_services();
        let workflow_id = services
            .workflows()
            .create_workflow(CreateWorkflowOptions::new("Routes", vec![]))
            .await
            .unwrap();
        let config = route_config();
        add_command(&workflow_id.to_string(), "router", Some(config.to_string()))
            .execute(services.steps())
            .await
            .unwrap();

        let human = StepShowCommand {
            id: vertebrae_core::fixture_id("router"),
        }
        .execute(services.steps())
        .await
        .unwrap();
        assert!(!human.contains("Prompt:"));
        assert!(human.contains("Route Config:"));
        assert!(human.contains("\"future\""));

        let json = Command::Step(StepCommand::Show(StepShowCommand {
            id: vertebrae_core::fixture_id("router"),
        }))
        .execute_json(&services)
        .await
        .unwrap();
        let CommandResult::Json(json) = json else {
            panic!("step show --json should return the raw step");
        };
        assert_eq!(json["step_type"], "route");
        assert_eq!(
            json["config"],
            serde_json::json!({"version": 1, "route_config": config})
        );
        assert!(json.get("prompt").is_none());

        let mut update = update_command("router");
        update.prompt = Some(String::new());
        let error = update.execute(services.steps()).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("config: $.prompt: is not supported for route steps"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn route_invariants_reject_invalid_arguments_before_mutation() {
        let services = mock_services();
        let workflow_id = services
            .workflows()
            .create_workflow(CreateWorkflowOptions::new("Routes", vec![]))
            .await
            .unwrap();

        let mut non_route = add_command(
            &workflow_id.to_string(),
            "execute",
            Some(route_config().to_string()),
        );
        non_route.step_type = CliStepType::LlmInference;
        let error = non_route.execute(services.steps()).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("$.route_config: is not supported for llm_inference steps"),
            "{error}"
        );
        assert!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("execute"))
                .await
                .unwrap()
                .is_none()
        );

        let mut prompted_route = add_command(&workflow_id.to_string(), "prompted", None);
        prompted_route.prompt = Some("write this".to_string());
        let error = prompted_route.execute(services.steps()).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("$.prompt: is not supported for route steps"),
            "{error}"
        );
        assert!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("prompted"))
                .await
                .unwrap()
                .is_none()
        );

        let malformed = add_command(
            &workflow_id.to_string(),
            "malformed",
            Some("{not-json}".to_string()),
        );
        let error = malformed.execute(services.steps()).await.unwrap_err();
        assert!(error.to_string().contains("Invalid --route-config JSON"));
        assert!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("malformed"))
                .await
                .unwrap()
                .is_none()
        );

        add_command(&workflow_id.to_string(), "conflict", None)
            .execute(services.steps())
            .await
            .unwrap();
        let mut conflict = update_command("conflict");
        conflict.route_config = Some(route_config().to_string());
        conflict.clear_route_config = true;
        let error = conflict.execute(services.steps()).await.unwrap_err();
        assert!(error.to_string().contains("cannot be used together"));
        assert_eq!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("conflict"))
                .await
                .unwrap()
                .unwrap()
                .route_config()
                .cloned(),
            None
        );
    }

    #[tokio::test]
    async fn config_updates_are_patches_on_an_immutable_step_type() {
        let services = mock_services();
        let workflow_id = services
            .workflows()
            .create_workflow(CreateWorkflowOptions::new("Routes", vec![]))
            .await
            .unwrap();
        StepAddCommand {
            name: "Implement".to_string(),
            workflow: workflow_id.to_string(),
            id: Some(vertebrae_core::fixture_id("implement")),
            harness: Some(CliHarness::Claude),
            skill: vec!["rust".to_string()],
            prompt: Some("first".to_string()),
            model: Some("opus".to_string()),
            output_schema: Some(r#"{"type":"object"}"#.to_string()),

            ..Default::default()
        }
        .execute(services.steps())
        .await
        .unwrap();

        let mut update = update_command("implement");
        update.prompt = Some("second".to_string());
        update.execute(services.steps()).await.unwrap();
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("implement"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(step.step_type(), StepType::LlmInference);
        assert_eq!(step.prompt(), Some("second"));
        assert_eq!(step.skills(), ["rust"]);
        assert_eq!(step.agent_config().unwrap().model.as_deref(), Some("opus"));
        assert_eq!(
            step.output_schema(),
            Some(&serde_json::json!({"type": "object"}))
        );

        let mut clear = update_command("implement");
        clear.clear_output_schema = true;
        clear.execute(services.steps()).await.unwrap();
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("implement"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(step.output_schema(), None);
        assert_eq!(step.prompt(), Some("second"));

        let mut retarget = update_command("implement");
        retarget.route_config = Some(route_config().to_string());
        let error = retarget.execute(services.steps()).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("$.route_config: is not supported for llm_inference steps"),
            "{error}"
        );
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("implement"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(step.step_type(), StepType::LlmInference);
        assert_eq!(step.route_config(), None);
    }
}

// ============================================================================
// structured_inference step tests
// ============================================================================

#[cfg(test)]
mod structured_inference_tests {
    use super::*;
    use vertebrae_core::{StepConfig, StepType, StructuredInferenceConfig};

    fn add_cmd(workflow_id: String, step_type: CliStepType) -> StepAddCommand {
        StepAddCommand {
            name: "Classify".to_string(),
            workflow: workflow_id,
            id: Some(vertebrae_core::fixture_id("classify")),
            harness: Some(CliHarness::Claude),
            step_type,
            ..Default::default()
        }
    }

    fn update_cmd(id: &str) -> StepUpdateCommand {
        let id = &vertebrae_core::fixture_id(id);
        StepUpdateCommand {
            id: id.to_string(),
            ..Default::default()
        }
    }

    async fn mk_workflow() -> (vertebrae_core::VertebraeServices, String) {
        let services = mock_services();
        let workflow_id = services
            .workflows()
            .create_workflow(CreateWorkflowOptions::new("Default", vec![]))
            .await
            .unwrap();
        (services, workflow_id.to_string())
    }

    fn structured(step: &vertebrae_core::Step) -> &StructuredInferenceConfig {
        match step.config() {
            Some(StepConfig::StructuredInference(config)) => config,
            other => panic!("expected structured_inference config, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn create_persists_config_and_show_returns_it() {
        let (services, workflow_id) = mk_workflow().await;
        let questions_path = std::env::temp_dir().join(format!(
            "vtb-structured-questions-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &questions_path,
            r#"{"ok":{"type":"choice","instructions":"is this okay?","criteria":["yes","no"]}}"#,
        )
        .unwrap();

        let mut add = add_cmd(workflow_id, CliStepType::StructuredInference);
        add.provider = Some("typesafe".to_string());
        add.model = Some("jev".to_string());
        add.state = Some(r#"{"title":"{{ task.title }}"}"#.to_string());
        add.questions = Some(format!("@{}", questions_path.display()));
        add.execute(services.steps()).await.unwrap();
        std::fs::remove_file(&questions_path).ok();

        let step = StepShowCommand {
            id: vertebrae_core::fixture_id("classify"),
        }
        .get_step(services.steps())
        .await
        .unwrap();
        assert_eq!(step.step_type(), StepType::StructuredInference);
        let config = structured(&step);
        assert_eq!(config.provider.as_deref(), Some("typesafe"));
        assert_eq!(config.model.as_deref(), Some("jev"));
        assert_eq!(
            config.state,
            Some(serde_json::json!({"title": "{{ task.title }}"}))
        );
        assert_eq!(
            config.questions,
            Some(
                serde_json::json!({"ok": {"type": "choice", "instructions": "is this okay?", "criteria": ["yes", "no"]}})
            )
        );

        let shown = StepShowCommand {
            id: vertebrae_core::fixture_id("classify"),
        }
        .execute(services.steps())
        .await
        .unwrap();
        assert!(
            shown.contains("Step Type:     structured_inference"),
            "{shown}"
        );
        assert!(shown.contains("Provider:      typesafe"), "{shown}");
        assert!(shown.contains("Model:         jev"), "{shown}");
    }

    #[tokio::test]
    async fn plain_string_state_is_sent_as_a_template() {
        let (services, workflow_id) = mk_workflow().await;
        let mut add = add_cmd(workflow_id, CliStepType::StructuredInference);
        add.provider = Some("typesafe".to_string());
        add.model = Some("jev".to_string());
        add.state = Some("{{ task.description }}".to_string());
        add.questions = Some(
            r#"{"label":{"type":"noul","instructions":"label","criteria":{"true":"label","false":"not label"}}}"#.to_string(),
        );
        add.execute(services.steps()).await.unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("classify"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            structured(&step).state,
            Some(serde_json::json!("{{ task.description }}"))
        );
    }

    #[tokio::test]
    async fn updating_questions_leaves_provider_model_and_state() {
        let (services, workflow_id) = mk_workflow().await;
        let mut add = add_cmd(workflow_id, CliStepType::StructuredInference);
        add.provider = Some("typesafe".to_string());
        add.model = Some("jev".to_string());
        add.state = Some(r#"["{{ task.title }}"]"#.to_string());
        add.questions = Some(
            r#"{"label":{"type":"noul","instructions":"label","criteria":{"true":"label","false":"not label"}}}"#.to_string(),
        );
        add.execute(services.steps()).await.unwrap();

        let mut update = update_cmd("classify");
        update.questions =
            Some(r#"{"ok":{"type":"noul","instructions":"okay?","criteria":{"true":"yes","false":"no"}}}"#.to_string());
        update.execute(services.steps()).await.unwrap();

        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("classify"))
            .await
            .unwrap()
            .unwrap();
        let config = structured(&step);
        assert_eq!(config.provider.as_deref(), Some("typesafe"));
        assert_eq!(config.model.as_deref(), Some("jev"));
        assert_eq!(config.state, Some(serde_json::json!(["{{ task.title }}"])));
        assert_eq!(
            config.questions,
            Some(
                serde_json::json!({"ok": {"type": "noul", "instructions": "okay?", "criteria": {"true": "yes", "false": "no"}}})
            )
        );

        let mut update = update_cmd("classify");
        update.provider = Some("other".to_string());
        update.harness = Some(CliHarness::Typesafe);
        update.model = Some("m2".to_string());
        update.execute(services.steps()).await.unwrap();
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("classify"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(structured(&step).provider.as_deref(), Some("other"));
        assert_eq!(structured(&step).model.as_deref(), Some("m2"));
        assert!(step.agent_config().is_none());
    }

    #[tokio::test]
    async fn llm_inference_rejects_state_and_fields() {
        let (services, workflow_id) = mk_workflow().await;
        for (state, fields, field) in [
            (Some("{}".to_string()), None, "state"),
            (
                None,
                Some(
                    r#"{"label":{"type":"noul","instructions":"label","criteria":{"true":"label","false":"not label"}}}"#
                        .to_string(),
                ),
                "questions",
            ),
        ] {
            let mut add = add_cmd(workflow_id.clone(), CliStepType::LlmInference);
            add.state = state;
            add.questions = fields;
            let error = add.execute(services.steps()).await.unwrap_err().to_string();
            assert!(
                error.contains(&format!(
                    "config: $.{field}: is not supported for llm_inference steps"
                )),
                "{error}"
            );
        }
        assert!(
            services
                .steps()
                .get_step(vertebrae_core::Id::fixture("classify"))
                .await
                .unwrap()
                .is_none()
        );

        let mut add = add_cmd(workflow_id, CliStepType::LlmInference);
        add.provider = Some("openai".to_string());
        add.harness = Some(CliHarness::Codex);
        add.execute(services.steps()).await.unwrap();
        let mut update = update_cmd("classify");
        update.questions = Some(
            r#"{"label":{"type":"noul","instructions":"label","criteria":{"true":"label","false":"not label"}}}"#.to_string(),
        );
        let error = update
            .execute(services.steps())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("config: $.questions: is not supported for llm_inference steps"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn structured_inference_rejects_agent_config_flags() {
        let (services, workflow_id) = mk_workflow().await;
        let mut add = add_cmd(workflow_id, CliStepType::StructuredInference);
        add.provider = Some("typesafe".to_string());
        add.prompt = Some("not here".to_string());
        let error = add.execute(services.steps()).await.unwrap_err().to_string();
        assert!(
            error.contains("config: $.prompt: is not supported for structured_inference steps"),
            "{error}"
        );

        let mut add = add_cmd(
            services
                .workflows()
                .create_workflow(CreateWorkflowOptions::new("Other", vec![]))
                .await
                .unwrap()
                .to_string(),
            CliStepType::StructuredInference,
        );
        add.reasoning_effort = Some("high".to_string());
        let error = add.execute(services.steps()).await.unwrap_err().to_string();
        assert!(
            error.contains(
                "config: $.agent_config: is not supported for structured_inference steps"
            ),
            "{error}"
        );
    }
}

#[cfg(test)]
mod execute_authoring_tests {
    use super::*;
    use async_trait::async_trait;
    use clap::Parser;
    use serde_json::{Value, json};
    use std::sync::Mutex;
    use vertebrae_core::{
        ExecuteConfig, ServiceResult, Step, StepConfig, StepService, StepType, StepUpdate,
    };

    const WORKFLOW: &str = "a1b2c3d4-0000-4000-8000-000000000006";
    const STEP: &str = "a1b2c3d4-0000-4000-8000-000000000007";
    const SCRIPT: &str =
        "#{ total: steps.producer.output.quantity * steps.producer.output.unit_price }";
    const SCHEMA: &str =
        r#"{"type":"object","properties":{"total":{"type":"number"}},"required":["total"]}"#;

    #[derive(Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: StepCommand,
    }

    fn add(extra: &[&str]) -> Box<StepAddCommand> {
        let mut args = vec![
            "test",
            "add",
            "Transform",
            "--workflow",
            WORKFLOW,
            "--id",
            STEP,
            "--step-type",
            "execute",
        ];
        args.extend_from_slice(extra);
        let StepCommand::Add(cmd) = TestCli::try_parse_from(args).unwrap().command else {
            panic!("expected add")
        };
        cmd
    }

    fn update(extra: &[&str]) -> Box<StepUpdateCommand> {
        let mut args = vec!["test", "update", STEP];
        args.extend_from_slice(extra);
        let StepCommand::Update(cmd) = TestCli::try_parse_from(args).unwrap().command else {
            panic!("expected update")
        };
        cmd
    }

    fn snapshot() -> Step {
        let mut step =
            Step::new("Transform", tid(WORKFLOW)).with_config(StepConfig::Execute(ExecuteConfig {
                version: 1,
                script: SCRIPT.to_string(),
                context: None,
                output_schema: serde_json::from_str(SCHEMA).unwrap(),
            }));
        step.id = Some(tid(STEP));
        step
    }

    /// Records service mutations without doing any service-side validation, so
    /// rejected commands prove validation happened before the mutation call.
    #[derive(Default)]
    struct RecordingSteps {
        existing: Option<Step>,
        created: Mutex<Vec<Step>>,
        updated: Mutex<Vec<StepUpdate>>,
    }

    impl RecordingSteps {
        fn with_snapshot() -> Self {
            Self {
                existing: Some(snapshot()),
                ..Self::default()
            }
        }
        fn assert_no_mutations(&self) {
            assert!(self.created.lock().unwrap().is_empty());
            assert!(self.updated.lock().unwrap().is_empty());
        }
    }

    #[async_trait]
    impl StepService for RecordingSteps {
        async fn create_step(&self, step: &Step) -> ServiceResult<Step> {
            self.create_step_with_id(tid(STEP), step).await
        }
        async fn create_step_with_id(&self, id: StepId, step: &Step) -> ServiceResult<Step> {
            self.created.lock().unwrap().push(step.clone());
            let mut created = step.clone();
            created.id = Some(tid(&id.to_string()));
            Ok(created)
        }
        async fn get_step(&self, id: StepId) -> ServiceResult<Option<Step>> {
            assert_eq!(id, tid(STEP));
            Ok(self.existing.clone())
        }
        async fn update_step(&self, id: StepId, updates: &StepUpdate) -> ServiceResult<WorkflowId> {
            assert_eq!(id, tid(STEP));
            self.updated.lock().unwrap().push(StepUpdate {
                name: updates.name.clone(),
                goal: updates.goal.clone(),
                harness: updates.harness,
                config: updates.config.clone(),
                persistence_options: updates.persistence_options.clone(),
                transitions_to: updates.transitions_to.clone(),
                transition_sessions: updates.transition_sessions.clone(),
                order: updates.order,
            });
            Ok(tid(WORKFLOW))
        }
        async fn list_steps_for_workflow(&self, id: WorkflowId) -> ServiceResult<Vec<Step>> {
            assert_eq!(id, tid(WORKFLOW));
            Ok(self.existing.clone().into_iter().collect())
        }
        async fn resolve_short_id(&self, _: &str, _: Option<WorkflowId>) -> ServiceResult<StepId> {
            panic!("unused")
        }
        async fn step_exists(&self, _: StepId) -> ServiceResult<bool> {
            panic!("unused")
        }
        async fn get_step_by_id(&self, _: StepId) -> ServiceResult<Option<Step>> {
            panic!("unused")
        }
        async fn delete_step(&self, _: StepId) -> ServiceResult<()> {
            panic!("unused")
        }
        async fn get_initial_step(&self, _: WorkflowId) -> ServiceResult<Option<Step>> {
            panic!("unused")
        }
        async fn get_transitions(&self, _: StepId) -> ServiceResult<Vec<Step>> {
            panic!("unused")
        }
        async fn get_finish_steps(&self, _: WorkflowId) -> ServiceResult<Vec<Step>> {
            panic!("unused")
        }
        async fn list_all_steps(&self) -> ServiceResult<Vec<Step>> {
            panic!("unused")
        }
    }

    struct ScriptFile(std::path::PathBuf);
    impl ScriptFile {
        fn new(contents: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("vtb-execute-{}.rhai", uuid::Uuid::now_v7()));
            std::fs::write(&path, contents).unwrap();
            Self(path)
        }
        fn flag(&self) -> String {
            format!("@{}", self.0.display())
        }
    }
    impl Drop for ScriptFile {
        fn drop(&mut self) {
            std::fs::remove_file(&self.0).ok();
        }
    }

    #[tokio::test]
    async fn inline_and_file_creation_send_authored_config_without_harness() {
        let file = ScriptFile::new(SCRIPT);
        for source in [SCRIPT.to_string(), file.flag()] {
            let service = RecordingSteps::default();
            let result = add(&["--script", &source, "--output-schema", SCHEMA])
                .execute_result(&service)
                .await
                .unwrap();
            assert_eq!(result, STEP);
            let created = service.created.lock().unwrap();
            assert_eq!(created.len(), 1);
            let step = &created[0];
            assert_eq!(step.step_type(), StepType::Execute);
            assert_eq!(step.harness, None);
            assert_eq!(step.execute().unwrap().context, None);
            assert_eq!(
                step.execute().unwrap().definition_value(),
                json!({
                    "version":1,"script":SCRIPT,"output_schema":serde_json::from_str::<Value>(SCHEMA).unwrap()
                })
            );
            assert!(service.updated.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn script_and_schema_updates_send_only_requested_fields() {
        let file = ScriptFile::new("#{ total: inputs.quantity * 12 }");
        for source in ["#{ total: 36 }".to_string(), file.flag()] {
            let service = RecordingSteps::with_snapshot();
            update(&["--script", &source])
                .execute(&service)
                .await
                .unwrap();
            let updates = service.updated.lock().unwrap();
            assert_eq!(updates.len(), 1);
            let expected = if source.starts_with('@') {
                "#{ total: inputs.quantity * 12 }"
            } else {
                &source
            };
            assert_eq!(
                updates[0].config,
                Some(json!({"script":expected}).as_object().unwrap().clone())
            );
            assert_eq!(updates[0].harness, None);
        }
        let service = RecordingSteps::with_snapshot();
        update(&[
            "--output-schema",
            r#"{"type":"object","additionalProperties":false}"#,
        ])
        .execute(&service)
        .await
        .unwrap();
        assert_eq!(
            service.updated.lock().unwrap()[0].config,
            Some(
                json!({"output_schema":{"type":"object","additionalProperties":false}})
                    .as_object()
                    .unwrap()
                    .clone()
            )
        );
    }

    #[tokio::test]
    async fn update_preserves_version_and_unchanged_schema_or_script_in_storage() {
        let services = mock_services();
        services.steps().create_step(&snapshot()).await.unwrap();
        update(&["--script", "#{ total: 48 }"])
            .execute(services.steps())
            .await
            .unwrap();
        let after = services.steps().get_step(tid(STEP)).await.unwrap().unwrap();
        let config = after.execute().unwrap();
        assert_eq!(config.version, 1);
        assert_eq!(config.script, "#{ total: 48 }");
        assert_eq!(
            config.output_schema,
            serde_json::from_str::<Value>(SCHEMA).unwrap()
        );
        assert_eq!(config.context, None);
        update(&["--output-schema", r#"{"type":"object"}"#])
            .execute(services.steps())
            .await
            .unwrap();
        let after = services.steps().get_step(tid(STEP)).await.unwrap().unwrap();
        let config = after.execute().unwrap();
        assert_eq!(config.version, 1);
        assert_eq!(config.script, "#{ total: 48 }");
        assert_eq!(config.output_schema, json!({"type":"object"}));
        assert_eq!(config.context, None);
    }

    #[tokio::test]
    async fn invalid_script_or_schema_rejected_before_create_and_update_mutations() {
        let whitespace = ScriptFile::new(" \n\t");
        let missing = format!("@/vtb-missing-{}.rhai", uuid::Uuid::now_v7());
        for (args, message) in [
            (vec!["--output-schema", SCHEMA], "require --script"),
            (vec!["--script", SCRIPT], "require --output-schema"),
            (
                vec!["--script", " \n\t", "--output-schema", SCHEMA],
                "non-empty script",
            ),
            (
                vec!["--script", missing.as_str(), "--output-schema", SCHEMA],
                "Failed to read --script file",
            ),
            (
                vec!["--script", SCRIPT, "--output-schema", "{"],
                "Invalid --output-schema JSON",
            ),
            (
                vec!["--script", SCRIPT, "--output-schema", "true"],
                "JSON Schema object",
            ),
            (
                vec!["--script", SCRIPT, "--output-schema", "null"],
                "JSON Schema object",
            ),
            (
                vec![
                    "--script",
                    SCRIPT,
                    "--output-schema",
                    r#"{"type":"banana"}"#,
                ],
                "invalid JSON Schema",
            ),
        ] {
            let service = RecordingSteps::default();
            let error = add(&args).execute(&service).await.unwrap_err().to_string();
            assert!(error.contains(message), "{args:?}: {error}");
            service.assert_no_mutations();
        }
        let whitespace_flag = whitespace.flag();
        for (args, message) in [
            (vec!["--script", ""], "non-empty script"),
            (
                vec!["--script", whitespace_flag.as_str()],
                "non-empty script",
            ),
            (
                vec!["--script", missing.as_str()],
                "Failed to read --script file",
            ),
            (vec!["--output-schema", "{"], "Invalid --output-schema JSON"),
            (vec!["--output-schema", "[]"], "JSON Schema object"),
            (vec!["--output-schema", "false"], "JSON Schema object"),
            (
                vec!["--output-schema", r#"{"type":"banana"}"#],
                "invalid JSON Schema",
            ),
            (vec!["--clear-output-schema"], "cannot be cleared"),
        ] {
            let service = RecordingSteps::with_snapshot();
            let error = update(&args)
                .execute(&service)
                .await
                .unwrap_err()
                .to_string();
            assert!(error.contains(message), "{args:?}: {error}");
            service.assert_no_mutations();
        }
    }

    #[tokio::test]
    async fn execute_rejects_harness_provider_and_agent_flags_before_mutation() {
        for args in [
            vec!["--harness", "claude"],
            vec!["--provider", "openai"],
            vec!["--model", "gpt-5.5"],
            vec!["--agent", "agent.md"],
            vec!["--skill", "test"],
            vec!["--agent-config", r#"{"provider":"openai"}"#],
            vec!["--prompt", "hello"],
            vec!["--reasoning-effort", "high"],
            vec!["--speed-tier", "fast"],
            vec!["--personality", "friendly"],
            vec!["--verbosity", "high"],
            vec!["--codex-model-provider", "azure"],
            vec!["--state", "{}"],
            vec!["--questions", "{}"],
        ] {
            let mut create_args = vec!["--script", SCRIPT, "--output-schema", SCHEMA];
            create_args.extend_from_slice(&args);
            let service = RecordingSteps::default();
            let error = add(&create_args)
                .execute(&service)
                .await
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("not supported for execute steps"),
                "{args:?}: {error}"
            );
            service.assert_no_mutations();
            let service = RecordingSteps::with_snapshot();
            let error = update(&args)
                .execute(&service)
                .await
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("not supported for execute steps"),
                "{args:?}: {error}"
            );
            service.assert_no_mutations();
        }
        for flag in [
            "--clear-agents",
            "--clear-skills",
            "--clear-prompt",
            "--clear-speed-tier",
            "--clear-personality",
            "--clear-verbosity",
        ] {
            let service = RecordingSteps::with_snapshot();
            let error = update(&[flag])
                .execute(&service)
                .await
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("not supported for execute steps"),
                "{flag}: {error}"
            );
            service.assert_no_mutations();
        }
    }

    #[tokio::test]
    async fn execute_list_reports_no_harness() {
        let service = RecordingSteps::with_snapshot();
        let listed = StepListCommand {
            workflow: WORKFLOW.to_string(),
        }
        .execute(&service)
        .await
        .unwrap();
        assert!(
            listed.contains("type: execute, harness: (none)"),
            "{listed}"
        );
        assert!(!listed.contains("server-default"), "{listed}");
    }

    #[tokio::test]
    async fn other_types_require_harness_and_reject_script_before_mutation() {
        for step_type in [
            CliStepType::LlmInference,
            CliStepType::StructuredInference,
            CliStepType::Route,
            CliStepType::WaitChildren,
            CliStepType::HumanInput,
            CliStepType::Stop,
            CliStepType::Finish,
        ] {
            let service = RecordingSteps::default();
            let mut command = add(&["--script", SCRIPT, "--output-schema", SCHEMA]);
            command.step_type = step_type.clone();
            let error = command.execute(&service).await.unwrap_err().to_string();
            assert!(
                error.contains("--harness is required"),
                "{step_type:?}: {error}"
            );
            service.assert_no_mutations();

            command.harness = Some(CliHarness::Claude);
            if StepType::from(step_type.clone()) == StepType::Stop {
                command.transitions_to = vec![WORKFLOW.to_string()];
            }
            let error = command.execute(&service).await.unwrap_err().to_string();
            assert!(error.contains("config:"), "{step_type:?}: {error}");
            service.assert_no_mutations();

            let mut service = RecordingSteps::with_snapshot();
            service.existing.as_mut().unwrap().kind =
                vertebrae_core::StepKind::default_for(&step_type.into()).unwrap();
            let error = update(&["--script", SCRIPT])
                .execute(&service)
                .await
                .unwrap_err()
                .to_string();
            assert!(error.contains("config:"), "{error}");
            service.assert_no_mutations();
        }
    }
}

// ============================================================================
// wait_children session tests
// ============================================================================

#[cfg(test)]
mod wait_children_session_tests {
    use super::route_config_tests::update_command;
    use super::*;
    use vertebrae_core::{SessionDirective, SessionMode, StepConfig};

    const SOURCE: &str = "a1b2c3d4-0000-4000-8000-0000000000aa";

    fn fork_arg() -> SessionArg {
        SessionArg {
            mode: SessionMode::Fork,
            step_id: Some(SOURCE.to_string()),
        }
    }

    fn fork() -> SessionDirective {
        SessionDirective {
            mode: SessionMode::Fork,
            step_id: Some(tid(SOURCE)),
        }
    }

    fn add_wait(workflow: &str, session: Option<SessionArg>) -> StepAddCommand {
        StepAddCommand {
            name: "Wait".to_string(),
            workflow: workflow.to_string(),
            id: Some(vertebrae_core::fixture_id("wait")),
            harness: Some(CliHarness::Claude),
            step_type: CliStepType::WaitChildren,
            children_session: session,
            ..Default::default()
        }
    }

    async fn session(services: &vertebrae_core::VertebraeServices) -> Option<SessionDirective> {
        match services
            .steps()
            .get_step(vertebrae_core::Id::fixture("wait"))
            .await
            .unwrap()
            .unwrap()
            .config()
        {
            Some(StepConfig::WaitChildren(config)) => config.session.clone(),
            other => panic!("expected a wait_children config, got {other:?}"),
        }
    }

    #[test]
    fn children_session_flag_parses_mode_and_source() {
        assert_eq!(
            parse_session_directive(&format!("fork:{SOURCE}")),
            Ok(fork())
        );
        assert_eq!(
            parse_session_directive("resume"),
            Ok(SessionDirective {
                mode: SessionMode::Resume,
                step_id: None,
            })
        );
        assert!(parse_session_directive(&format!("new:{SOURCE}")).is_err());
        assert!(parse_session_directive("fork:not-a-step").is_err());
    }

    #[tokio::test]
    async fn wait_children_session_is_added_shown_cleared_and_kept_across_other_updates() {
        let services = mock_services();
        let workflow_id = services
            .workflows()
            .create_workflow(CreateWorkflowOptions::new("Parent", vec![]))
            .await
            .unwrap();
        add_wait(&workflow_id.to_string(), Some(fork_arg()))
            .execute(services.steps())
            .await
            .unwrap();
        assert_eq!(session(&services).await, Some(fork()));

        let human = StepShowCommand {
            id: vertebrae_core::fixture_id("wait"),
        }
        .execute(services.steps())
        .await
        .unwrap();
        assert!(
            human.contains(&format!("Children Session: fork step {SOURCE}")),
            "{human}"
        );

        let CommandResult::Json(json) = Command::Step(StepCommand::Show(StepShowCommand {
            id: vertebrae_core::fixture_id("wait"),
        }))
        .execute_json(&services)
        .await
        .unwrap() else {
            panic!("step show --json should return the raw step");
        };
        assert_eq!(
            json["config"]["session"],
            serde_json::json!({"mode": "fork", "step_id": SOURCE})
        );

        let mut update = update_command("wait");
        update.clear_children_session = true;
        update.execute(services.steps()).await.unwrap();
        assert_eq!(session(&services).await, None);
        let human = StepShowCommand {
            id: vertebrae_core::fixture_id("wait"),
        }
        .execute(services.steps())
        .await
        .unwrap();
        assert!(human.contains("Children Session: (none)"), "{human}");

        let mut update = update_command("wait");
        update.children_session = Some(fork_arg());
        update.execute(services.steps()).await.unwrap();
        assert_eq!(session(&services).await, Some(fork()));

        let mut update = update_command("wait");
        update.output_schema = Some(r#"{"type":"object"}"#.to_string());
        update.execute(services.steps()).await.unwrap();
        assert_eq!(session(&services).await, Some(fork()));
        let step = services
            .steps()
            .get_step(vertebrae_core::Id::fixture("wait"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step.config().and_then(|config| match config {
                StepConfig::WaitChildren(config) => config.output_schema.clone(),
                _ => None,
            }),
            Some(serde_json::json!({"type": "object"}))
        );
    }

    #[tokio::test]
    async fn children_session_is_rejected_off_wait_children_and_with_clear() {
        let services = mock_services();
        let workflow_id = services
            .workflows()
            .create_workflow(CreateWorkflowOptions::new("Parent", vec![]))
            .await
            .unwrap();
        let mut add = add_wait(&workflow_id.to_string(), Some(fork_arg()));
        add.step_type = CliStepType::LlmInference;
        let error = add.execute(services.steps()).await.unwrap_err().to_string();
        assert!(
            error.contains("config: $.session: is not supported for llm_inference steps"),
            "{error}"
        );

        add_wait(&workflow_id.to_string(), None)
            .execute(services.steps())
            .await
            .unwrap();
        let mut update = update_command("wait");
        update.children_session = Some(fork_arg());
        update.clear_children_session = true;
        let error = update
            .execute(services.steps())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("--children-session and --clear-children-session"),
            "{error}"
        );
    }
}

// ============================================================================
// human_input config tests
// ============================================================================

#[cfg(test)]
mod human_input_config_tests {
    use super::route_config_tests::update_command;
    use super::*;
    use vertebrae_core::{HumanInputConfig, StepConfig};

    fn add_gate(workflow: &str) -> StepAddCommand {
        StepAddCommand {
            name: "Approve".to_string(),
            workflow: workflow.to_string(),
            id: Some(vertebrae_core::fixture_id("gate")),
            harness: Some(CliHarness::Claude),
            step_type: CliStepType::HumanInput,
            output_schema: Some(r#"{"type":"object","required":["approved"]}"#.to_string()),
            role: Some("Review as a release manager".to_string()),
            question: Some("Approve {{ task.title }}?".to_string()),
            artifact: Some("approval".to_string()),
            ..Default::default()
        }
    }

    async fn gate_config(services: &vertebrae_core::VertebraeServices) -> HumanInputConfig {
        match services
            .steps()
            .get_step(vertebrae_core::Id::fixture("gate"))
            .await
            .unwrap()
            .unwrap()
            .config()
        {
            Some(StepConfig::HumanInput(config)) => config.clone(),
            other => panic!("expected a human_input config, got {other:?}"),
        }
    }

    async fn show(services: &vertebrae_core::VertebraeServices) -> String {
        StepShowCommand {
            id: vertebrae_core::fixture_id("gate"),
        }
        .execute(services.steps())
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn human_input_config_is_added_shown_updated_and_cleared() {
        let services = mock_services();
        let workflow_id = services
            .workflows()
            .create_workflow(CreateWorkflowOptions::new("Gated", vec![]))
            .await
            .unwrap();
        add_gate(&workflow_id.to_string())
            .execute(services.steps())
            .await
            .unwrap();
        let schema = serde_json::json!({"type": "object", "required": ["approved"]});
        assert_eq!(
            gate_config(&services).await,
            HumanInputConfig {
                version: 2,
                role: Some("Review as a release manager".to_string()),
                question: Some("Approve {{ task.title }}?".to_string()),
                artifact: Some("approval".to_string()),
                output_schema: Some(schema.clone()),
                draftable: false,
            }
        );

        let human = show(&services).await;
        assert!(
            human.contains("Role:          Review as a release manager"),
            "{human}"
        );
        assert!(
            human.contains("Question:      Approve {{ task.title }}?"),
            "{human}"
        );
        assert!(human.contains("Artifact:      approval"), "{human}");
        assert!(human.contains("\"approved\""), "{human}");

        let CommandResult::Json(json) = Command::Step(StepCommand::Show(StepShowCommand {
            id: vertebrae_core::fixture_id("gate"),
        }))
        .execute_json(&services)
        .await
        .unwrap() else {
            panic!("step show --json should return the raw step");
        };
        assert_eq!(json["config"]["artifact"], "approval");
        assert_eq!(json["config"]["output_schema"], schema);

        let path = std::env::temp_dir().join(format!("vtb-question-{}.md", uuid::Uuid::now_v7()));
        std::fs::write(&path, "Review the plan").unwrap();
        let mut update = update_command("gate");
        update.question = Some(format!("@{}", path.display()));
        update.artifact = Some("plan_review".to_string());
        update.execute(services.steps()).await.unwrap();
        std::fs::remove_file(&path).unwrap();
        let config = gate_config(&services).await;
        assert_eq!(config.question.as_deref(), Some("Review the plan"));
        assert_eq!(config.role.as_deref(), Some("Review as a release manager"));
        assert_eq!(config.artifact.as_deref(), Some("plan_review"));
        assert_eq!(config.output_schema, Some(schema));

        let mut update = update_command("gate");
        update.clear_role = true;
        update.clear_question = true;
        update.clear_artifact = true;
        update.clear_output_schema = true;
        update.execute(services.steps()).await.unwrap();
        assert_eq!(gate_config(&services).await, HumanInputConfig::default());
        let human = show(&services).await;
        assert!(human.contains("Role:          (none)"), "{human}");
        assert!(human.contains("Question:      (none)"), "{human}");
        assert!(human.contains("Artifact:      (none)"), "{human}");
    }

    #[tokio::test]
    async fn human_input_flags_are_rejected_off_human_input_and_with_clear() {
        let services = mock_services();
        let workflow_id = services
            .workflows()
            .create_workflow(CreateWorkflowOptions::new("Gated", vec![]))
            .await
            .unwrap();
        let mut add = add_gate(&workflow_id.to_string());
        add.step_type = CliStepType::LlmInference;
        add.output_schema = None;
        let error = add.execute(services.steps()).await.unwrap_err().to_string();
        assert!(
            error.contains("is not supported for llm_inference steps"),
            "{error}"
        );

        add_gate(&workflow_id.to_string())
            .execute(services.steps())
            .await
            .unwrap();
        let mut update = update_command("gate");
        update.artifact = Some("approval".to_string());
        update.clear_artifact = true;
        let error = update
            .execute(services.steps())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("--artifact and --clear-artifact cannot be used together"),
            "{error}"
        );

        let mut update = update_command("gate");
        update.prompt = Some("nope".to_string());
        let error = update
            .execute(services.steps())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("$.prompt: is not supported for human_input steps"),
            "{error}"
        );
    }
}
