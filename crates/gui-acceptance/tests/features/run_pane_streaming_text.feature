Feature: Run panes stream assistant text and report usage
  The daemon publishes each harness text delta through Sacrum, which
  broadcasts it to the GUI without storing it and persists only the item's
  completed snapshot. A run pane in the chat must grow one assistant message while
  it streams, replace it with the snapshot without duplicating text, show
  the usage Sacrum rolled up for the execution, and show the final text
  exactly once after a reload from storage. After completion the thread
  folds an agent message that equals the step output into the output card,
  which applies to Codex, whose output is the agent's final text. Each scenario drives the full
  daemon → provider mock → Sacrum → GUI path for one harness.

  Scenario: Claude text deltas stream into one assistant message
    Given the daemon is running for the project
    And I create a workflow with:
      | name | Claude Streaming Workflow |
    And I create a step "Claude Streaming Step" in the workflow "Claude Streaming Workflow" via the CLI
    And the step runs on the "claude" harness
    And the "claude" mock streams "stream-alpha", "stream-beta" and "stream-gamma" reporting 120 input, 300 cached and 45 output tokens
    And the streaming step transitions to a finish step
    And the GUI is on the pipeline view
    And I select factory "No Factory"
    When I create a task with:
      | title    | Claude Streaming Task     |
      | workflow | Claude Streaming Workflow |
    And I start the task workflow via the CLI
    And I open the created task's run in the chat
    And I release the first text from the streaming mock
    Then the only assistant message should read "stream-alpha" within 30 seconds
    And the GUI should not show "stream-beta" within 1 seconds
    When I release the remaining text from the streaming mock
    And I wait up to 30 seconds for the task to have a completed execution
    Then the conversation should show "stream-alpha stream-beta stream-gamma" exactly once within 15 seconds
    And the element with test id "run-pane-tokens-raw" should read "120 raw" within 15 seconds
    And the element with test id "run-pane-tokens-cache" should read "300 cache" within 15 seconds
    And the element with test id "run-pane-tokens-output" should read "45 out" within 15 seconds
    And Sacrum stores the assistant text "stream-alpha stream-beta stream-gamma" once and no text deltas
    When I reload the GUI and reopen the created task's run in the chat
    Then the conversation should show "stream-alpha stream-beta stream-gamma" exactly once within 15 seconds
    And the element with test id "run-pane-tokens-cache" should read "300 cache" within 15 seconds

  Scenario: Codex text deltas stream into one assistant message
    Given the daemon is running for the project
    And I create a workflow with:
      | name | Codex Streaming Workflow |
    And I create a step "Codex Streaming Step" in the workflow "Codex Streaming Workflow" via the CLI
    And the step runs on the "codex" harness
    And the "codex" mock streams "stream-alpha", "stream-beta" and "stream-gamma" reporting 220 input, 160 cached and 35 output tokens
    And the streaming step transitions to a finish step
    And the GUI is on the pipeline view
    And I select factory "No Factory"
    When I create a task with:
      | title    | Codex Streaming Task     |
      | workflow | Codex Streaming Workflow |
    And I start the task workflow via the CLI
    And I open the created task's run in the chat
    And I release the first text from the streaming mock
    Then the only assistant message should read "stream-alpha" within 30 seconds
    And the GUI should not show "stream-beta" within 1 seconds
    When I release the remaining text from the streaming mock
    And I wait up to 30 seconds for the task to have a completed execution
    Then the conversation should show "stream-alpha stream-beta stream-gamma" exactly once within 15 seconds
    And the element with test id "run-pane-tokens-raw" should read "220 raw" within 15 seconds
    And the element with test id "run-pane-tokens-cache" should read "160 cache" within 15 seconds
    And the element with test id "run-pane-tokens-output" should read "35 out" within 15 seconds
    And Sacrum stores the assistant text "stream-alpha stream-beta stream-gamma" once and no text deltas
    When I reload the GUI and reopen the created task's run in the chat
    Then the conversation should show "stream-alpha stream-beta stream-gamma" exactly once within 15 seconds
    And the element with test id "run-pane-tokens-cache" should read "160 cache" within 15 seconds
