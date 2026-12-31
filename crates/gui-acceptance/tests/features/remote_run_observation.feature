Feature: A run at another location outlives the desktop app
  The project's only checkout is on a headless installation. The desktop app
  shows the run there, is closed while the run is still working, and finds the
  whole conversation and the worktree's changes after it is opened again.
  distributed_execution.feature in the daemon suite covers how tickets are split
  between two installations.

  Scenario: Close the app during remote work and inspect the result later
    Given only a headless installation has a checkout of the project
    And I create a workflow with:
      | name | Remote Workflow |
    And I create a step "Remote Step" in the workflow "Remote Workflow" via the CLI
    And the step runs on the "claude" harness
    And the "claude" mock streams "remote-alpha", "remote-beta" and "remote-gamma" reporting 220 input, 160 cached and 35 output tokens
    And the streaming step transitions to a finish step
    And the GUI is on the pipeline view
    And I select factory "No Factory"
    When I create a task with:
      | title    | Remote Task     |
      | workflow | Remote Workflow |
    And the task is placed in a worktree of the headless checkout that adds "result.txt" with "built remotely"
    And I start the task workflow via the CLI
    And I open the created task's run in the chat
    And I release the first text from the streaming mock
    Then the only assistant message should read "remote-alpha" within 30 seconds
    When I close the GUI application
    And I release the remaining text from the streaming mock
    And I wait up to 30 seconds for the task to have a completed execution
    And I start the GUI application again
    And I open the created task's run in the chat
    Then the conversation should show "remote-alpha remote-beta remote-gamma" exactly once within 15 seconds
    And the run should be shown at the headless installation
    When I follow the run's work link
    Then the work should add "result.txt" with "built remotely"
