Feature: Revise rejected human input gate answers
  A TaskRun waiting at a human_input gate offers Resolve. Resolve opens a
  local chat bound to the gate: the harness starts with hidden instructions
  carrying the gate's question, schema and exact submit command, the agent
  speaks first, and Resolve reopens the same chat rather than starting another.
  Mock Claude writes no provider transcript, so after a frontend restart the
  reopened chat is identified by its resumable session, not replayed messages.
  When the review loops a rejected answer back, the same chat shows the new
  attempt and receives one hidden evaluation turn with the reasons; the chat
  shows the gate closed once the run finishes or stops.
  A gate whose output schema Sacrum accepts field by field is answered through
  its durable draft instead: the protocol records answers with vtb gate, the
  chat shows each field's progress, stalled conversations are steered back to
  what is still needed, a chat whose session ended is replaced by one that
  starts from the draft, and simple gates can be answered without a chat.

  Scenario: A rejected resolution is explained in the same chat until the run finishes
    Given the daemon is running for the project
    And I create a workflow with:
      | name | Gate Review Workflow |
    And I create a step "draft" in the workflow "Gate Review Workflow" via the CLI
    And I create a reviewed human_input step "approve" with question "Approve {{ task.title }}?" and artifact "approval" in the workflow "Gate Review Workflow" via the CLI
    And the GUI is showing the task list
    When I create a task with:
      | title    | Gate Review Task     |
      | workflow | Gate Review Workflow |
    And I transition the task to step "approve" via the CLI
    And I start the task workflow via the CLI
    And I open the created task's run in the chat
    Then the human_input gate should offer Resolve within 15 seconds
    When I click on the element with test id "human-input-gate-resolve"
    Then the local chat should show 1 completed assistant responses within 10 seconds
    And the GUI should show "Drafting" within 10 seconds
    When I resolve the waiting gate's "approval" artifact with '{"approved": false, "reason": "The rollback plan is missing."}' via the CLI
    Then the GUI should show "Rejected · attempt 2" within 20 seconds
    And the gate chat should receive 1 evaluation turn for attempt 2 with reasons "The rollback plan is missing."
    And the local chat should be ready for a message within 10 seconds
    And the local chat should show no user messages
    When I resolve the waiting gate's "approval" artifact with '{"approved": true, "reason": "The rollback plan is attached."}' via the CLI
    Then the GUI should show "Gate closed" within 20 seconds
    And the harness should have recorded exactly 1 evaluation turn

  Scenario: A rejected draft returns with its answers kept for revision
    Given the daemon is running for the project
    And I create a workflow with:
      | name | Gate Draft Review Workflow |
    And I create a step "draft" in the workflow "Gate Draft Review Workflow" via the CLI
    And I create a reviewed draftable human_input step "approve" with question "Approve {{ task.title }}?" and artifact "approval" in the workflow "Gate Draft Review Workflow" via the CLI
    And the GUI is showing the task list
    When I create a task with:
      | title    | Gate Draft Review Task     |
      | workflow | Gate Draft Review Workflow |
    And I transition the task to step "approve" via the CLI
    And I start the task workflow via the CLI
    And I open the created task's run in the chat
    Then the human_input gate should offer Resolve within 15 seconds
    When I click on the element with test id "human-input-gate-resolve"
    Then the local chat should show 1 completed assistant responses within 10 seconds
    When I set the waiting gate's draft to '{"approved": false, "reason": "The rollback plan is missing."}' via the CLI
    And I submit the waiting gate's draft via the CLI
    Then the GUI should show "Rejected · attempt 2" within 20 seconds
    And the gate chat should receive 1 evaluation turn for attempt 2 with reasons "The rollback plan is missing."
    And the evaluation turn should present 'reason: "The rollback plan is missing."' as a previous answer
    And the gate draft progress should show "reason" as "answered" within 10 seconds
    And the local chat should be ready for a message within 10 seconds
    And the harness should have recorded exactly 1 evaluation turn
