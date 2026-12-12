Feature: ACP structured output
  An ACP workflow step with an output_schema hands the agent an ephemeral
  StructuredOutput MCP tool. The step completes only with an answer the tool
  accepted, and Sacrum persists that answer like any other structured output.

  Background:
    Given a configured daemon test environment with the mock ACP agent

  Scenario: A repaired submission completes the step and persists the answer
    Given a workflow with one ACP inference step using "mock-acp" and an output schema
    And the run step transitions to finish
    And the step is configured with persistence logical name "verdict"
    And a task assigned to the workflow
    When the ACP agent submits "invalid,valid" and then "" after the nudge
    And I orchestrate the task
    And I wait for the execution to reach status "completed"
    And I wait for its TaskRun to reach status "completed"
    Then the execution output contains "approved"
    And the execution output contains "0.92"
    And the task has one "verdict" artifact with JSON body '{"verdict":"approved","score":0.92}'

  Scenario: Tool permission requests follow the daemon's bypass policy
    Given a workflow with one ACP inference step using "mock-acp" and an output schema
    And the run step transitions to finish
    And the step is configured with persistence logical name "verdict"
    And a task assigned to the workflow
    When the ACP agent submits "tool-permission,agy-permission,valid" and then "" after the nudge
    And I orchestrate the task
    And I wait for the execution to reach status "completed"
    And I wait for its TaskRun to reach status "completed"
    Then the execution output contains "approved"
    And the task has one "verdict" artifact with JSON body '{"verdict":"approved","score":0.92}'

  Scenario: An agent that answers only after the nudge completes the step
    Given a workflow with one ACP inference step using "mock-acp" and an output schema
    And the run step transitions to finish
    And a task assigned to the workflow
    When the ACP agent submits "" and then "valid" after the nudge
    And I orchestrate the task
    And I wait for the execution to reach status "completed"
    Then the execution output contains "approved"

  Scenario: An agent that never submits fails the step without an artifact
    Given a workflow with one ACP inference step using "mock-acp" and an output schema
    And the run step transitions to finish
    And the step is configured with persistence logical name "verdict"
    And a task assigned to the workflow
    When the ACP agent submits "invalid" and then "" after the nudge
    And I orchestrate the task
    And I wait for the execution to reach status "failed"
    And I wait for its TaskRun to reach status "failed"
    Then the execution output contains "StructuredOutput"
    And the task has no artifact named "verdict"

  Scenario: An agent without HTTP MCP support completes via stdio MCP fallback
    Given a workflow with one ACP inference step using "mock-acp-no-http" and an output schema
    And the run step transitions to finish
    And the step is configured with persistence logical name "verdict"
    And a task assigned to the workflow
    When the ACP agent submits "invalid,valid" and then "" after the nudge
    And I orchestrate the task
    And I wait for the execution to reach status "completed"
    And I wait for its TaskRun to reach status "completed"
    Then the execution output contains "approved"
    And the task has one "verdict" artifact with JSON body '{"verdict":"approved","score":0.92}'
