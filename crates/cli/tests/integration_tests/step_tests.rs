use super::mock::mock_services;
use serde_json::json;
use vertebrae_cli::commands::step::*;
use vertebrae_cli::commands::{Command, CommandResult};
use vertebrae_core::{
    CreateWorkflowOptions, HumanInputConfig, SessionDirective, SessionMode, StepConfig, StepHarness,
};
use vertebrae_sacrum_client::GraphqlClient;

async fn mk_workflow() -> (GraphqlClient, String) {
    let services = mock_services();
    let wf = services
        .create_workflow(CreateWorkflowOptions::new("Default", vec![]))
        .await
        .unwrap();
    (services, wf.to_string())
}

fn base_add(workflow: &str, name: &str) -> StepAddCommand {
    StepAddCommand {
        name: name.to_string(),
        workflow: workflow.to_string(),
        harness: Some(CliHarness::Claude),
        ..Default::default()
    }
}

fn base_update(id: &str) -> StepUpdateCommand {
    StepUpdateCommand {
        id: id.to_string(),
        ..Default::default()
    }
}

async fn run_json(cmd: Command, services: &GraphqlClient) -> serde_json::Value {
    match cmd.execute_json(services).await.unwrap() {
        CommandResult::Json(v) => v,
        other => panic!("expected json result, got {other}"),
    }
}

#[tokio::test]
async fn step_crud_list_show_update_delete_and_json_contracts() {
    let (services, wf) = mk_workflow().await;
    let step_id = vertebrae_core::fixture_id("crud-step");
    let target_id = vertebrae_core::fixture_id("target-step");

    let mut add_target = base_add(&wf, "Target");
    add_target.id = Some(target_id.clone());
    add_target.step_type = CliStepType::Finish;
    assert!(
        add_target
            .execute(&services)
            .await
            .unwrap()
            .contains(&target_id)
    );

    let mut add = base_add(&wf, "Review");
    add.id = Some(step_id.clone());
    add.goal = Some("Verify code".into());
    add.order = 2;
    add.agent = vec!["reviewer".into()];
    add.skill = vec!["rust".into()];
    add.prompt = Some("Check diff".into());
    add.output_schema = Some(r#"{"type":"object"}"#.into());
    add.persistence_options = Some(r#"{"artifact":{"logical_name":"step_result"}}"#.into());
    add.agent_config = Some(r#"{"model":"opus","max_budget_usd":5.0}"#.into());
    add.transitions_to = vec![target_id.clone()];
    let created = Command::Step(StepCommand::Add(Box::new(add)))
        .execute(&services)
        .await
        .unwrap();
    assert!(created.to_string().contains(&step_id));

    let list_text = StepListCommand {
        workflow: wf.to_uppercase(),
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(list_text.contains("Review") && list_text.contains("opus"));

    let list_json = run_json(
        Command::Step(StepCommand::List(StepListCommand {
            workflow: wf.clone(),
        })),
        &services,
    )
    .await;
    assert_eq!(list_json.as_array().unwrap().len(), 2);

    let show_text = StepShowCommand {
        id: step_id.to_uppercase(),
    }
    .execute(&services)
    .await
    .unwrap();
    for needle in [
        "Review",
        "Verify code",
        "reviewer",
        "rust",
        "opus",
        "Check diff",
        "step_result",
    ] {
        assert!(
            show_text.contains(needle),
            "missing {needle} in:\n{show_text}"
        );
    }

    let mut update = base_update(&step_id);
    update.name = Some("Updated Review".into());
    update.goal = Some("New goal".into());
    update.order = Some(5);
    update.clear_agents = true;
    update.clear_skills = true;
    update.clear_prompt = true;
    update.clear_transitions = true;
    update.persistence_options = Some(r#"{"artifact":{"logical_name":"latest_result"}}"#.into());
    update.execute(&services).await.unwrap();

    let updated = services
        .get_step(vertebrae_core::Id::fixture("crud-step"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(updated.name, "Updated Review");
    assert_eq!(updated.goal.as_deref(), Some("New goal"));
    assert_eq!(updated.order, 5);
    assert!(updated.transitions_to.is_empty());
    assert_eq!(
        updated.persistence_options,
        Some(json!({ "artifact": { "logical_name": "latest_result" } }))
    );

    let mut clear_persist = base_update(&step_id);
    clear_persist.clear_persistence_options = true;
    clear_persist.execute(&services).await.unwrap();
    assert_eq!(
        services
            .get_step(vertebrae_core::Id::fixture("crud-step"))
            .await
            .unwrap()
            .unwrap()
            .persistence_options,
        None
    );

    assert!(
        StepDeleteCommand {
            id: step_id.to_uppercase(),
            force: true
        }
        .execute(&services)
        .await
        .unwrap()
        .contains("Deleted step:")
    );
    assert!(
        StepShowCommand {
            id: step_id.clone()
        }
        .execute(&services)
        .await
        .is_err()
    );
    assert!(
        StepDeleteCommand {
            id: step_id,
            force: false
        }
        .execute(&services)
        .await
        .is_err()
    );

    let empty_wf = services
        .create_workflow(CreateWorkflowOptions::new("Empty", vec![]))
        .await
        .unwrap();
    assert!(
        StepListCommand {
            workflow: empty_wf.to_string()
        }
        .execute(&services)
        .await
        .unwrap()
        .contains("No steps found")
    );
}

#[tokio::test]
async fn provider_harness_and_agent_config_overlay_invariants() {
    let (services, wf) = mk_workflow().await;

    for (idx, (cli_harness, expected)) in [
        (CliHarness::Claude, StepHarness::Claude),
        (CliHarness::Codex, StepHarness::Codex),
        (CliHarness::Typesafe, StepHarness::Typesafe),
        (CliHarness::Acp, StepHarness::Acp),
    ]
    .into_iter()
    .enumerate()
    {
        let mut add = base_add(&wf, &format!("H{idx}"));
        add.harness = Some(cli_harness);
        let id = add.execute_result(&services).await.unwrap();
        let step = services
            .get_step(id.parse().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(step.harness, Some(expected));
    }

    let mut add_codex = base_add(&wf, "Codex");
    add_codex.harness = Some(CliHarness::Codex);
    add_codex.provider = Some("openai".into());
    add_codex.model = Some("gpt-5.4".into());
    add_codex.codex_model_provider = Some("openrouter".into());
    add_codex.reasoning_effort = Some("high".into());
    add_codex.speed_tier = Some(CliSpeedTier::Fast);
    add_codex.personality = Some("pragmatic".into());
    add_codex.verbosity = Some(CliOutputVerbosity::High);
    add_codex.agent_config = Some(r#"{"max_budget_usd":7.5}"#.into());
    let codex_id = add_codex.execute_result(&services).await.unwrap();

    let stored = services
        .get_step(codex_id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    let cfg = stored.agent_config().unwrap();
    assert_eq!(cfg.model.as_deref(), Some("gpt-5.4"));
    assert_eq!(cfg.codex_model_provider.as_deref(), Some("openrouter"));
    assert_eq!(cfg.reasoning_effort.as_deref(), Some("high"));
    assert_eq!(cfg.max_budget_usd, Some(7.5));

    let mut upd_effort = base_update(&codex_id);
    upd_effort.reasoning_effort = Some("xhigh".into());
    upd_effort.execute(&services).await.unwrap();
    let stored = services
        .get_step(codex_id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        stored.agent_config().unwrap().model.as_deref(),
        Some("gpt-5.4")
    );
    assert_eq!(
        stored.agent_config().unwrap().reasoning_effort.as_deref(),
        Some("xhigh")
    );

    let mut switch_with_codex_provider = base_update(&codex_id);
    switch_with_codex_provider.harness = Some(CliHarness::Claude);
    switch_with_codex_provider.provider = Some("anthropic".into());
    assert!(switch_with_codex_provider.execute(&services).await.is_err());

    let mut claude_max = base_add(&wf, "ClaudeMax");
    claude_max.harness = Some(CliHarness::Claude);
    claude_max.provider = Some("anthropic".into());
    claude_max.model = Some("claude-opus-4-6".into());
    claude_max.reasoning_effort = Some("max".into());
    let claude_id = claude_max.execute_result(&services).await.unwrap();

    let mut switch_openai = base_update(&claude_id);
    switch_openai.harness = Some(CliHarness::Codex);
    switch_openai.provider = Some("openai".into());
    switch_openai.model = Some("gpt-5.4".into());
    switch_openai.execute(&services).await.unwrap();
    let switched = services
        .get_step(claude_id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(switched.harness, Some(StepHarness::Codex));
    assert_eq!(switched.agent_config().unwrap().reasoning_effort, None);

    let mut missing_harness = base_update(&codex_id);
    missing_harness.provider = Some("openai".into());
    assert!(missing_harness.execute(&services).await.is_err());

    let mut custom = base_add(&wf, "Custom");
    custom.harness = Some(CliHarness::Claude);
    custom.provider = Some("my-gateway".into());
    custom.model = Some("custom-model".into());
    assert!(custom.execute(&services).await.is_ok());

    let bad_adds: Vec<StepAddCommand> = vec![
        {
            let mut c = base_add(&wf, "BadJson");
            c.agent_config = Some("{bad".into());
            c
        },
        {
            let mut c = base_add(&wf, "MismatchHarness");
            c.harness = Some(CliHarness::Claude);
            c.provider = Some("openai".into());
            c
        },
        {
            let mut c = base_add(&wf, "BadCodexModel");
            c.harness = Some(CliHarness::Codex);
            c.provider = Some("openai".into());
            c.model = Some("claude-opus-4-6".into());
            c
        },
        {
            let mut c = base_add(&wf, "TypesafeEffort");
            c.harness = Some(CliHarness::Typesafe);
            c.reasoning_effort = Some("high".into());
            c
        },
        {
            let mut c = base_add(&wf, "CustomCodexProvider");
            c.provider = Some("my-gateway".into());
            c.codex_model_provider = Some("openrouter".into());
            c
        },
        {
            let mut c = base_add(&wf, "AnthropicCodexProvider");
            c.provider = Some("anthropic".into());
            c.codex_model_provider = Some("openrouter".into());
            c
        },
    ];
    for bad in bad_adds {
        assert!(
            bad.execute(&services).await.is_err(),
            "expected err for {}",
            bad.name
        );
    }
}

#[tokio::test]
async fn route_structured_execute_wait_and_human_input_step_contracts() {
    let (services, wf) = mk_workflow().await;
    let route_id = vertebrae_core::fixture_id("route-step");
    let target_id = vertebrae_core::fixture_id("route-target");

    let mut add_target = base_add(&wf, "Target");
    add_target.id = Some(target_id.clone());
    add_target.step_type = CliStepType::Finish;
    add_target.execute(&services).await.unwrap();

    let mut add_route = base_add(&wf, "Router");
    add_route.id = Some(route_id.clone());
    add_route.step_type = CliStepType::Route;
    add_route.route_config = Some(r#"{"rules":[{"id":"r1","target":"t"}],"default":null}"#.into());
    add_route.execute(&services).await.unwrap();

    let show_route = StepShowCommand {
        id: route_id.clone(),
    }
    .execute(&services)
    .await
    .unwrap();
    assert!(show_route.contains("Route Config:") && show_route.contains("Route Sessions:"));

    let mut clear_route = base_update(&route_id);
    clear_route.clear_route_config = true;
    clear_route.execute(&services).await.unwrap();
    let mut bad_route_prompt = base_update(&route_id);
    bad_route_prompt.prompt = Some("nope".into());
    assert!(bad_route_prompt.execute(&services).await.is_err());

    let mut add_si = base_add(&wf, "Structured");
    add_si.step_type = CliStepType::StructuredInference;
    add_si.provider = Some("system-one".into());
    add_si.model = Some("s1-fast".into());
    add_si.state = Some("{{ task.title }}".into());
    add_si.questions =
        Some(r#"{"ok":{"type":"noul","instructions":"check","criteria":["c1"]}}"#.into());
    let si_id = add_si.execute_result(&services).await.unwrap();
    let si_show = StepShowCommand { id: si_id.clone() }
        .execute(&services)
        .await
        .unwrap();
    assert!(si_show.contains("system-one") && si_show.contains("{{ task.title }}"));

    let mut upd_si = base_update(&si_id);
    upd_si.questions =
        Some(r#"{"score":{"type":"score","instructions":"rate","criteria":["c2"]}}"#.into());
    upd_si.execute(&services).await.unwrap();
    let si_step = services
        .get_step(si_id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    let Some(StepConfig::StructuredInference(si_cfg)) = si_step.config() else {
        panic!("expected StructuredInference");
    };
    assert_eq!(si_cfg.provider.as_deref(), Some("system-one"));
    assert_eq!(si_cfg.model.as_deref(), Some("s1-fast"));

    let mut add_exec = StepAddCommand {
        name: "Exec".into(),
        workflow: wf.clone(),
        step_type: CliStepType::Execute,
        script: Some("#{ ok: true }".into()),
        output_schema: Some(r#"{"type":"object"}"#.into()),
        ..Default::default()
    };
    let exec_id = add_exec.execute_result(&services).await.unwrap();
    assert_eq!(
        services
            .get_step(exec_id.parse().unwrap())
            .await
            .unwrap()
            .unwrap()
            .harness,
        None
    );
    assert!(
        StepListCommand {
            workflow: wf.clone()
        }
        .execute(&services)
        .await
        .unwrap()
        .contains("harness: (none)")
    );

    let mut bad_exec_harness = base_update(&exec_id);
    bad_exec_harness.harness = Some(CliHarness::Claude);
    assert!(bad_exec_harness.execute(&services).await.is_err());

    let mut bad_exec_clear = base_update(&exec_id);
    bad_exec_clear.clear_output_schema = true;
    assert!(bad_exec_clear.execute(&services).await.is_err());

    add_exec.harness = Some(CliHarness::Claude);
    assert!(add_exec.execute(&services).await.is_err());

    let mut add_wait = base_add(&wf, "Wait");
    add_wait.step_type = CliStepType::WaitChildren;
    add_wait.children_session = Some(SessionArg {
        mode: SessionMode::Fork,
        step_id: Some(target_id.clone()),
    });
    let wait_id = add_wait.execute_result(&services).await.unwrap();
    let wait_step = services
        .get_step(wait_id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    let Some(StepConfig::WaitChildren(wait_cfg)) = wait_step.config() else {
        panic!("expected WaitChildren");
    };
    assert_eq!(
        wait_cfg.session,
        Some(SessionDirective {
            mode: SessionMode::Fork,
            step_id: Some(target_id.parse().unwrap()),
        })
    );
    let mut clear_wait = base_update(&wait_id);
    clear_wait.clear_children_session = true;
    clear_wait.execute(&services).await.unwrap();

    let mut add_gate = base_add(&wf, "Gate");
    add_gate.step_type = CliStepType::HumanInput;
    add_gate.role = Some("reviewer".into());
    add_gate.question = Some("Approve {{ task.title }}?".into());
    add_gate.artifact = Some("plan".into());
    let gate_id = add_gate.execute_result(&services).await.unwrap();

    let gate_json = run_json(
        Command::Step(StepCommand::Show(StepShowCommand {
            id: gate_id.clone(),
        })),
        &services,
    )
    .await;
    assert_eq!(gate_json["step_type"], "human_input");

    let gate_step = services
        .get_step(gate_id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    let Some(StepConfig::HumanInput(HumanInputConfig {
        role,
        question,
        artifact,
        ..
    })) = gate_step.config()
    else {
        panic!("expected HumanInput");
    };
    assert_eq!(role.as_deref(), Some("reviewer"));
    assert_eq!(question.as_deref(), Some("Approve {{ task.title }}?"));
    assert_eq!(artifact.as_deref(), Some("plan"));

    let mut conflict = base_update(&gate_id);
    conflict.role = Some("a".into());
    conflict.clear_role = true;
    assert!(conflict.execute(&services).await.is_err());

    let mut finish_with_transition = base_add(&wf, "BadFinish");
    finish_with_transition.step_type = CliStepType::Finish;
    finish_with_transition.transitions_to = vec![target_id];
    assert!(finish_with_transition.execute(&services).await.is_err());

    let mut stop_without_transition = base_add(&wf, "BadStop");
    stop_without_transition.step_type = CliStepType::Stop;
    assert!(stop_without_transition.execute(&services).await.is_err());

    let mut finish_bad_update = base_update(&vertebrae_core::fixture_id("route-target"));
    finish_bad_update.prompt = Some("not allowed".into());
    assert!(finish_bad_update.execute(&services).await.is_err());
}
