Feature: Step questions: prompt and agent-config

  Background:
    Given a configured Sacrum client
    And a workflow "test-wf" with steps "backlog, done"

  Scenario: Create a step with --prompt
    When I add a step "Review" to the workflow with flag "--prompt" and value "Check all tests pass"
    Then the command should succeed
    And the step "Review" in the workflow should have prompt "Check all tests pass"

  Scenario: Create a step with --agent-config JSON sets agent model
    When I add a step "Deploy" to the workflow with --agent-config model "claude-opus-4-6"
    Then the command should succeed
    And the step "Deploy" in the workflow should have agent model "claude-opus-4-6"

  Scenario: --model flag overrides model in --agent-config
    When I add a step "Build" to the workflow with --agent-config model "claude-haiku-4-5-20251001" and --model "claude-opus-4-6"
    Then the command should succeed
    And the step "Build" in the workflow should have agent model "claude-opus-4-6"

  Scenario: Create a Codex step with reasoning effort
    When I add a step "Codex" to the workflow with provider "openai", model "gpt-5.5", and reasoning effort "high"
    Then the command should succeed
    And the step "Codex" in the workflow should have agent_config field "provider" equal to "openai"
    And the step "Codex" in the workflow should have agent model "gpt-5.5"
    And the step "Codex" in the workflow should have agent_config field "reasoning_effort" equal to "high"

  Scenario: Create a Codex step with an upstream model provider
    When I add a step "OpenRouterCodex" to the workflow with provider "openai", codex model provider "openrouter", and model "deepseek/deepseek-v4-flash"
    Then the command should succeed
    And the step "OpenRouterCodex" in the workflow should have agent_config field "provider" equal to "openai"
    And the step "OpenRouterCodex" in the workflow should have agent_config field "codex_model_provider" equal to "openrouter"
    And the step "OpenRouterCodex" in the workflow should have agent model "deepseek/deepseek-v4-flash"

  Scenario: Update a Codex step with an upstream model provider
    When I add a step "ZaiCodex" to the workflow with provider "openai", model "gpt-5.5", and reasoning effort "medium"
    And I update the step "ZaiCodex" in the workflow with provider "openai", codex model provider "zai", and model "glm-5.1"
    Then the command should succeed
    And the step "ZaiCodex" in the workflow should have agent_config field "provider" equal to "openai"
    And the step "ZaiCodex" in the workflow should have agent_config field "codex_model_provider" equal to "zai"
    And the step "ZaiCodex" in the workflow should have agent model "glm-5.1"

  Scenario: Update a Codex step with reasoning effort preserves provider and model
    When I add a step "TunedCodex" to the workflow with provider "openai", model "gpt-5.5", and reasoning effort "medium"
    And I update the step "TunedCodex" in the workflow with flag "--reasoning-effort" and value "xhigh"
    Then the command should succeed
    And the step "TunedCodex" in the workflow should have agent_config field "provider" equal to "openai"
    And the step "TunedCodex" in the workflow should have agent model "gpt-5.5"
    And the step "TunedCodex" in the workflow should have agent_config field "reasoning_effort" equal to "xhigh"

  Scenario: Invalid reasoning effort is rejected
    When I add a step "BadCodex" to the workflow with provider "openai", model "gpt-5.5", and reasoning effort "minimal"
    Then the command should fail with "minimal"

  Scenario: Create an Anthropic step with reasoning effort
    When I add a step "Claude" to the workflow with provider "anthropic", model "opus", and reasoning effort "max"
    Then the command should succeed
    And the step "Claude" in the workflow should have agent_config field "reasoning_effort" equal to "max"

  Scenario: Codex step rejects the Claude-only max reasoning effort
    When I add a step "BadCodexMax" to the workflow with provider "openai", model "gpt-5.5", and reasoning effort "max"
    Then the command should fail with "not supported on the codex harness"

  Scenario: Create a Codex step with speed tier, personality, and verbosity
    When I add a step "ConfiguredCodex" to the workflow with provider "openai", model "gpt-5.5", speed tier "fast", personality "friendly", and verbosity "high"
    Then the command should succeed
    And the step "ConfiguredCodex" in the workflow should have agent_config field "provider" equal to "openai"
    And the step "ConfiguredCodex" in the workflow should have agent model "gpt-5.5"
    And the step "ConfiguredCodex" in the workflow should have agent_config field "speed_tier" equal to "fast"
    And the step "ConfiguredCodex" in the workflow should have agent_config field "personality" equal to "friendly"
    And the step "ConfiguredCodex" in the workflow should have agent_config field "verbosity" equal to "high"

  Scenario: Update a step with model settings and preserve existing configuration
    When I add a step "UpdatedCodex" to the workflow with provider "openai", model "gpt-5.5", and reasoning effort "medium"
    And I update the step "UpdatedCodex" in the workflow with speed tier "fast", personality "pragmatic", and verbosity "low"
    Then the command should succeed
    And the step "UpdatedCodex" in the workflow should have agent_config field "provider" equal to "openai"
    And the step "UpdatedCodex" in the workflow should have agent model "gpt-5.5"
    And the step "UpdatedCodex" in the workflow should have agent_config field "reasoning_effort" equal to "medium"
    And the step "UpdatedCodex" in the workflow should have agent_config field "speed_tier" equal to "fast"
    And the step "UpdatedCodex" in the workflow should have agent_config field "personality" equal to "pragmatic"
    And the step "UpdatedCodex" in the workflow should have agent_config field "verbosity" equal to "low"

  Scenario: Output verbosity alias configures a step
    When I add a step "VerbosityAlias" to the workflow with provider "openai", model "gpt-5.5"
    And I update the step "VerbosityAlias" in the workflow with flag "--output-verbosity" and value "low"
    Then the command should succeed
    And the step "VerbosityAlias" in the workflow should have agent_config field "verbosity" equal to "low"

  Scenario: Model settings can be cleared independently
    When I add a step "ClearableCodex" to the workflow with provider "openai", model "gpt-5.5", speed tier "fast", personality "friendly", and verbosity "high"
    And I update the step "ClearableCodex" in the workflow with flag "--clear-speed-tier" and no value
    Then the command should succeed
    And the step "ClearableCodex" in the workflow should not have agent_config field "speed_tier"
    When I update the step "ClearableCodex" in the workflow with flag "--clear-personality" and no value
    Then the command should succeed
    And the step "ClearableCodex" in the workflow should not have agent_config field "personality"
    When I update the step "ClearableCodex" in the workflow with flag "--clear-verbosity" and no value
    Then the command should succeed
    And the step "ClearableCodex" in the workflow should not have agent_config field "verbosity"

  Scenario: Anthropic step with output verbosity is rejected
    When I add a step "BadVerbosity" to the workflow with provider "anthropic", model "opus", and verbosity "high"
    Then the command should fail with "verbosity is currently supported only"

  Scenario: Codex step with unsupported personality is rejected
    When I add a step "BadPersonality" to the workflow with provider "openai", model "gpt-5.5", and personality "explanatory"
    Then the command should fail with "supported Codex values"

  Scenario: Anthropic step with Codex upstream model provider is rejected
    When I add a step "BadCodexProvider" to the workflow with provider "anthropic", codex model provider "openrouter", and model "opus"
    Then the command should fail with "only valid with --provider openai"

  Scenario: Codex provider-scoped model without upstream provider is rejected
    When I add a step "BadScopedModel" to the workflow with provider "openai", model "deepseek/deepseek-v4-flash"
    Then the command should fail with "not recognized by the built-in openai catalog"

  Scenario: Invalid --agent-config JSON fails with clear error
    When I add a step "Bad" to the workflow with invalid --agent-config JSON
    Then the command should fail with "--agent-config JSON"

  Scenario: Update a step's prompt
    When I add a step "Review" to the workflow
    And I update the step "Review" in the workflow with flag "--prompt" and value "Updated prompt text"
    Then the command should succeed
    And the step "Review" in the workflow should have prompt "Updated prompt text"

  Scenario: Create a step with --step-type route
    When I add a step "Router" to the workflow with flag "--step-type" and value "route"
    Then the command should succeed
    And the step "Router" in the workflow should have step_type "route"

  Scenario: Create a step with --step-type wait_children
    When I add a step "Barrier" to the workflow with flag "--step-type" and value "wait_children"
    Then the command should succeed
    And the step "Barrier" in the workflow should have step_type "wait_children"

  Scenario: Create a finish step without the legacy final marker
    When I add a step "Complete" to the workflow with flag "--step-type" and value "finish"
    Then the command should succeed
    And the step "Complete" in the workflow should have step_type "finish"
    When I show the step "Complete"
    Then the output should contain "Step Type:     finish"

  Scenario: Create a stop step with exactly one continuation
    When I add a stop step "Pause" to the workflow continuing to "done"
    Then the command should succeed
    And the step "Pause" in the workflow should have step_type "stop"
    When I show the step "Pause"
    Then the output should contain "Step Type:     stop"

  Scenario: Stop step creation requires a continuation
    When I add a step "InvalidPause" to the workflow with flag "--step-type" and value "stop"
    Then the command should fail with "exactly one outgoing transition"

  Scenario: Stop step creation rejects multiple continuations
    When I add a stop step "AmbiguousPause" to the workflow with continuations "backlog" and "done"
    Then the command should fail with "exactly one outgoing transition"

  Scenario: Step show JSON preserves finish step type
    When I add a step "JsonComplete" to the workflow with flag "--step-type" and value "finish"
    And I show the step "JsonComplete" as JSON
    Then the step show JSON should have step_type "finish"

  Scenario: Step show displays human_input step type
    When I add a step "Gate" to the workflow with flag "--step-type" and value "human_input"
    And I show the step "Gate"
    Then the output should contain "Step Type:     human_input"
    And the output should not contain "Step Type:     llm_inference"

  Scenario: Step show JSON preserves human_input step type
    When I add a step "JsonGate" to the workflow with flag "--step-type" and value "human_input"
    And I show the step "JsonGate" as JSON
    Then the step show JSON should have step_type "human_input"

  Scenario: A step's type cannot be changed
    When I add a step "Waiter" to the workflow
    And I update the step "Waiter" in the workflow with flag "--step-type" and value "wait_children"
    Then the command should fail with "--step-type"
    And the step "Waiter" in the workflow should have step_type "llm_inference"

  Scenario: Create and show a structured_inference step
    When I add a structured_inference step "Classify" to the workflow
    Then the command should succeed
    And the step "Classify" in the workflow should have step_type "structured_inference"
    And the step "Classify" in the workflow should have config field "provider" equal to "typesafe"
    And the step "Classify" in the workflow should have config field "model" equal to "jev"
    And the step "Classify" in the workflow should have the default structured_inference state and questions
    When I show the step "Classify"
    Then the output should contain "Step Type:     structured_inference"
    And the output should contain "Provider:      typesafe"
    And the output should contain "Model:         jev"
    When I show the step "Classify" as JSON
    Then the step show JSON should have step_type "structured_inference"

  Scenario: Updating structured_inference questions leaves provider, model, and state unchanged
    When I add a structured_inference step "Relabel" to the workflow
    And I replace the questions of structured_inference step "Relabel"
    Then the command should succeed
    And the step "Relabel" in the workflow should have the replacement structured_inference questions
    And the step "Relabel" in the workflow should have config field "provider" equal to "typesafe"
    And the step "Relabel" in the workflow should have config field "model" equal to "jev"

  Scenario: A structured_inference step without a provider is rejected by Sacrum
    When I add a structured_inference step "NoProvider" to the workflow without a provider
    Then the command should fail with "provider"
    And the step "NoProvider" in the workflow should not exist

  Scenario: structured_inference flags are rejected for other step types
    When I add a step "StatefulLlm" to the workflow with flag "--state" and value "{}"
    Then the command should fail with "config: $.state: is not supported for llm_inference steps"
    And the step "StatefulLlm" in the workflow should not exist
    When I add a step "PlainLlm" to the workflow
    And I update the step "PlainLlm" in the workflow with flag "--questions" and value "{}"
    Then the command should fail with "config: $.questions: is not supported for llm_inference steps"

  Scenario: Create a wait_children step with --output-schema
    When I add a step "Checker" to the workflow with --step-type "wait_children" and --output-schema
    Then the command should succeed
    And the step "Checker" in the workflow should have step_type "wait_children"
    And the step "Checker" in the workflow should have an output_schema

  Scenario: Retired step types are rejected
    When I add a step "Legacy" to the workflow with flag "--step-type" and value "evaluate"
    Then the command should fail with "evaluate"

  Scenario: Step type defaults to llm_inference
    When I add a step "Default" to the workflow
    Then the command should succeed
    And the step "Default" in the workflow should have step_type "llm_inference"

  Scenario: Updating one config field leaves the others unchanged
    When I add a step "Patched" to the workflow with provider "openai", model "gpt-5.5", and reasoning effort "medium"
    And I update the step "Patched" in the workflow with flag "--prompt" and value "Patched prompt"
    Then the command should succeed
    And the step "Patched" in the workflow should have prompt "Patched prompt"
    And the step "Patched" in the workflow should have agent model "gpt-5.5"
    And the step "Patched" in the workflow should have agent_config field "reasoning_effort" equal to "medium"

  Scenario: Update a step with --output-schema then --clear-output-schema
    When I add a step "Evaluator" to the workflow with --step-type "llm_inference" and --output-schema
    And I update the step "Evaluator" in the workflow with flag "--clear-output-schema" and no value
    Then the command should succeed
    And the step "Evaluator" in the workflow should not have an output_schema

  Scenario: Configure, replace, and clear a deterministic route
    When I add and configure a deterministic route step "Router" to the workflow
    Then the command should succeed
    And the step "Router" in the workflow should have step_type "route"
    When I show the step "Router"
    Then the output should contain "Step Type:     route"
    And the output should contain "Route Config:"
    And the output should contain "match_policy"
    When I show the step "Router" as JSON
    Then the step show JSON should contain the deterministic route config
    When I replace the route config for step "Router"
    Then the command should succeed
    When I show the step "Router" as JSON
    Then the step show JSON should contain the replacement route config
    When I update the step "Router" in the workflow with flag "--clear-route-config" and no value
    Then the command should succeed
    When I show the step "Router" as JSON
    Then the step show JSON should have null route_config

  Scenario: Route decisions carry session directives unchanged
    When I add and configure a deterministic route step "SessionRouter" to the workflow
    And I replace the route config for step "SessionRouter" with session directives
    Then the command should succeed
    When I show the step "SessionRouter" as JSON
    Then the step show JSON should contain the session route config
    And the step list JSON should report the session directives of route step "SessionRouter"
    When I show the step "SessionRouter"
    Then the output should show the session directive of each route decision

  Scenario: Route session directives without sessions show none
    When I add and configure a deterministic route step "PlainRouter" to the workflow
    And I show the step "PlainRouter"
    Then the output should contain "rules[0] approved: (none)"

  Scenario Outline: Sacrum rejects invalid route session directives with their path
    When I add and configure a deterministic route step "BadSessionRouter" to the workflow
    And I add a step "CodexPeer" to the workflow with flag "--provider" and value "openai"
    And I set the first rule of route step "BadSessionRouter" to target "<target>" with session '<session>'
    Then the command should fail with "<path>"
    And the error should contain "<message>"

    Examples:
      | target           | session                                          | path                       | message                       |
      | done             | {"mode":"continue"}                              | $.rules[0].session.mode    | must be new, resume, or fork  |
      | done             | {"mode":"resume","name":"x"}                     | $.rules[0].session.name    | is not allowed                |
      | done             | {"mode":"new","step_id":"<backlog>"}             | $.rules[0].session.step_id | is not allowed with mode new  |
      | done             | {"mode":"resume","step_id":"<BadSessionRouter>"} | $.rules[0].session.step_id | must be an llm_inference step |
      | done             | {"mode":"fork","step_id":"<CodexPeer>"}          | $.rules[0].session.step_id | must use the same harness     |
      | BadSessionRouter | {"mode":"resume"}                                | $.rules[0].session         | an llm_inference destination  |

  Scenario: inter_workflow route decisions carry session directives unchanged
    Given a second workflow "handoff-wf" with step "reviewer" reachable from the workflow
    When I add and configure a deterministic route step "HandoffRouter" to the workflow
    And I set the first rule of route step "HandoffRouter" to hand off to the second workflow with session '{"mode":"resume","step_id":"<backlog>"}'
    Then the command should succeed
    And the first rule of route step "HandoffRouter" should carry session '{"mode":"resume","step_id":"<backlog>"}' shown as "resume step <backlog>"
    When I set the first rule of route step "HandoffRouter" to hand off to the second workflow with session '{"mode":"fork","step_id":"<backlog>"}'
    Then the command should succeed
    And the first rule of route step "HandoffRouter" should carry session '{"mode":"fork","step_id":"<backlog>"}' shown as "fork step <backlog>"

  Scenario Outline: Sacrum rejects invalid inter_workflow route session directives with their path
    Given a second workflow "handoff-wf" with step "reviewer" reachable from the workflow
    When I add and configure a deterministic route step "BadHandoffRouter" to the workflow
    And I set the first rule of route step "BadHandoffRouter" to hand off to the second workflow with session '<session>'
    Then the command should fail with "<path>"
    And the error should contain "<message>"

    Examples:
      | session                              | path                       | message                                       |
      | {"mode":"resume"}                    | $.rules[0].session.step_id | is required with mode resume or fork          |
      | {"mode":"fork","step_id":"<reviewer>"} | $.rules[0].session.step_id | must be an llm_inference step in this workflow |
      | {"mode":"new","step_id":"<backlog>"} | $.rules[0].session.step_id | is not allowed with mode new                  |

  Scenario: wait_children steps carry a fork session directive unchanged
    When I add a wait_children step "Children" to the workflow with children session "fork:<backlog>"
    Then the command should succeed
    And the wait_children step "Children" should carry children session '{"mode":"fork","step_id":"<backlog>"}' shown as "fork step <backlog>"
    When I set the children session of step "Children" to "none"
    Then the command should succeed
    And the wait_children step "Children" should carry children session "none" shown as "(none)"
    When I set the children session of step "Children" to "fork:<backlog>"
    Then the command should succeed
    And the wait_children step "Children" should carry children session '{"mode":"fork","step_id":"<backlog>"}' shown as "fork step <backlog>"

  Scenario Outline: Sacrum rejects invalid wait_children session directives with their path
    When I add a step "Gate" to the workflow with flag "--step-type" and value "human_input"
    And I add a wait_children step "BadChildren" to the workflow with children session "<directive>"
    Then the command should fail with "<path>"
    And the error should contain "<message>"

    Examples:
      | directive        | path              | message                                        |
      | resume:<backlog> | $.session.mode    | must be fork                                   |
      | fork             | $.session.step_id | is required                                    |
      | fork:<Gate>      | $.session.step_id | must be an llm_inference step in this workflow |

  Scenario: Only wait_children steps take a children session
    When I add a step "Plain" to the workflow with flag "--children-session" and value "fork:a1b2c3d4"
    Then the command should fail with "$.session: is not supported for llm_inference steps"

  Scenario: Transitions carry session directives unchanged
    When I set the session of the transition from "backlog" to "done" to "resume"
    Then the command should succeed
    And the transition from "backlog" to "done" should have session '{"mode":"resume"}'
    And the step show output for "backlog" should list the transition to "done" with session "resume destination"
    When I set the session of the transition from "backlog" to "done" to "fork:<backlog>"
    Then the command should succeed
    And the transition from "backlog" to "done" should have session '{"mode":"fork","step_id":"<backlog>"}'
    And the step show output for "backlog" should list the transition to "done" with session "fork step <backlog>"
    When I reset the transitions of step "backlog" to their current destinations
    Then the command should succeed
    And the transition from "backlog" to "done" should have session '{"mode":"fork","step_id":"<backlog>"}'
    When I set the session of the transition from "backlog" to "done" to "none"
    Then the command should succeed
    And the transition from "backlog" to "done" should have session "none"
    And the step show output for "backlog" should not list transition sessions

  Scenario: A session directive must name an outgoing transition
    When I set the session of the transition from "done" to "backlog" to "resume"
    Then the command should fail with "not an outgoing transition"

  Scenario Outline: Sacrum rejects invalid transition session directives
    When I add a step "CodexPeer" to the workflow with flag "--provider" and value "openai"
    And I add a step "Gate" to the workflow with flag "--step-type" and value "human_input"
    And I add the transition from "<from>" to "<to>" with session "<directive>"
    Then the command should fail with "<path>"
    And the error should contain "<message>"

    Examples:
      | from    | to   | directive          | path      | message                                  |
      | backlog | done | resume:<CodexPeer> | $.session | must use the same harness                |
      | backlog | done | fork:<Gate>        | $.session | must be an llm_inference step            |
      | backlog | Gate | resume:<backlog>   | $.session | requires an llm_inference destination    |

  Scenario: Transitions leaving a route step cannot carry a session directive
    When I add and configure a deterministic route step "EdgeRouter" to the workflow
    And I set the session of the transition from "EdgeRouter" to "done" to "resume"
    Then the command should fail with "$.session"
    And the error should contain "not allowed on a transition leaving a route step"

  Scenario: Route drafts and local route JSON validation
    When I add a step "DraftRouter" to the workflow with flag "--step-type" and value "route"
    Then the command should succeed
    And the step "DraftRouter" in the workflow should have step_type "route"
    When I show the step "DraftRouter"
    Then the output should contain "Route Config:  (none)"
    When I update the step "DraftRouter" in the workflow with flag "--route-config" and value "{bad json}"
    Then the command should fail with "--route-config JSON"

  Scenario: Backend route validation keeps the offending path
    When I add and configure a deterministic route step "InvalidRouter" to the workflow
    And I update the configured route step "InvalidRouter" with an invalid reference
    Then the command should fail with "$.rules[0].when.ref"
    And the error should contain "route_config"

  Scenario: Route steps reject questions they do not declare
    When I add a step "PromptRouter" to the workflow with flag "--step-type" and value "route"
    Then the command should succeed
    When I update the step "PromptRouter" in the workflow with flag "--prompt" and value "route this"
    Then the command should fail with "config: $.prompt: is not supported for route steps"
    When I update the step "PromptRouter" in the workflow with flag "--output-schema" and value "{}"
    Then the command should fail with "config: $.output_schema: is not supported for route steps"

  Scenario: Structured-output persistence options round-trip and display
    When I add a step "Persisted" to the workflow with persistence logical name "step_result"
    Then the command should succeed
    And the step "Persisted" in the workflow should have persistence logical name "step_result"
    When I update the step "Persisted" in the workflow with persistence logical name "latest_result"
    Then the command should succeed
    And the step "Persisted" in the workflow should have persistence logical name "latest_result"
    When I show the step "Persisted"
    Then the output should contain "Persistence:"
    When I show the step "Persisted" as JSON
    Then the step show JSON should have persistence logical name "latest_result"

  Scenario: Invalid persistence JSON is rejected before mutation
    When I add a step "BadPersistenceJson" to the workflow with flag "--persistence-options" and value "{bad json}"
    Then the command should fail with "--persistence-options JSON"

  Scenario: Persistence requires an output schema
    When I add a step "MissingSchemaPersistence" to the workflow with persistence but no output schema
    Then the command should fail with "output_schema"

  Scenario: Unknown persistence keys are rejected by Sacrum
    When I add a step "UnknownPersistenceKey" to the workflow with an unknown persistence key
    Then the command should fail with "persistence"

  Scenario: Blank persistence logical names are rejected by Sacrum
    When I add a step "BlankPersistenceName" to the workflow with a blank persistence logical name
    Then the command should fail with "logical_name"

  Scenario: Overlong persistence logical names are rejected by Sacrum
    When I add a step "LongPersistenceName" to the workflow with an overlong persistence logical name
    Then the command should fail with "logical_name"

  Scenario Outline: Create and show each supported step harness
    When I add a step "HarnessStep" to the workflow with flag "--harness" and value "<harness>"
    Then the command should succeed
    And the step "HarnessStep" in the workflow should have harness "<harness>"
    When I show the step "HarnessStep" as JSON
    Then the step show JSON should have harness "<harness>"
    When I show the step "HarnessStep"
    Then the output should contain "Harness:       <harness>"

    Examples:
      | harness  |
      | claude   |
      | codex    |
      | typesafe |

  Scenario: Update a step harness
    When I add a step "HarnessToUpdate" to the workflow
    And I update the step "HarnessToUpdate" in the workflow with flag "--harness" and value "claude"
    Then the command should succeed
    And the step "HarnessToUpdate" in the workflow should have harness "claude"
    When I show the step "HarnessToUpdate"
    Then the output should contain "Harness:       claude"

  Scenario: Unsupported harness values are rejected by the CLI
    When I add a step "InvalidHarness" to the workflow with flag "--harness" and value "openai"
    Then the command should fail with "openai"
