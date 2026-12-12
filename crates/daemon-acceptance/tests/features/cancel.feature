Feature: Cancel a running step
  The mock sleeps long enough for the daemon to receive a cancel_step
  broadcast. The daemon stops the child process before reporting the
  execution as cancelled.

  Scenario: Cancel mid-sleep
    Given a configured daemon test environment
    And a workflow with one inference step
    And a task assigned to the workflow
    When the mock is scripted to sleep 15000 milliseconds
    And I start a TaskRun
    And Sacrum broadcasts cancel_step for the running execution
    And I wait for the execution to reach status "cancelled"
    Then the execution status is "cancelled"
