Feature: Run logs through the local API
  The desktop app shows a run from two sources: log events while it is
  connected, and pages or a trace it reads later. The daemon must deliver every
  record once and in order, keep text deltas out of storage, and report the
  usage of each attempt. Every read here uses a new connection.

  Scenario: An execute step logs its messages and command in order, without output
    Given a daemon with local API access
    And an execute step that logs around a held command
    And a task assigned to the workflow
    When I follow the run logs over the local API
    And I start a TaskRun
    Then the unfinished execution has delivered and stored exactly:
      | text      | execute-info |
      | tool_call | sh           |
    When I release the held command
    And I wait for the execution to reach status "completed"
    Then the finished execution has delivered and stored exactly:
      | text      | execute-info |
      | tool_call | sh           |
      | text      | execute-done |
    And no delivered or stored record contains the command's output
    And the delivery check fails for any missing, repeated or changed record
    And the records match the "execute" fixture that the desktop app's tests render

  Scenario: Equal adjacent messages stay separate
    Given a daemon with local API access
    And an execute step that logs "same-rhai-message" twice
    And a task assigned to the workflow
    When I follow the run logs over the local API
    And I start a TaskRun
    And I wait for the execution to reach status "completed"
    Then the finished execution has delivered and stored exactly:
      | text | same-rhai-message |
      | text | same-rhai-message |
    And the records match the "equal-messages" fixture that the desktop app's tests render

  Scenario: Log pages cover a long run once, even between equal messages
    Given a daemon with local API access
    And an execute step that logs 60 pairs of equal messages and a last one
    And a task assigned to the workflow
    When I follow the run logs over the local API
    And I start a TaskRun
    And I wait for the execution to reach status "completed"
    Then the finished execution has delivered and stored every message in order
    And a page boundary separates two equal messages

  Scenario Outline: <harness> text deltas are delivered but only the final text is stored
    Given a daemon with local API access
    And <workflow>
    And the run step transitions to finish
    And a task assigned to the workflow
    And the "<harness>" mock streams "stream-alpha", "stream-beta" and "stream-gamma" reporting <input> input, <cached> cached and <output> output tokens
    When I follow the run logs over the local API
    And I start a TaskRun
    And I release the first streamed text
    Then only the first text delta is delivered and no text is stored
    When I release the remaining streamed text
    And I wait for the execution to reach status "completed"
    Then the deltas are delivered in order and the final text is stored once
    And the log pages, trace and execution report the streamed usage
    And the stream check fails for any missing or repeated record or stored text delta
    And the records match the "<harness>" fixture that the desktop app's tests render

    Examples:
      | harness | workflow                                      | input | cached | output |
      | claude  | a workflow with one inference step              | 120   | 300    | 45     |
      | codex   | a workflow with one inference step using openai | 220   | 160    | 35     |
