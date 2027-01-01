Feature: Run history through the local API
  The desktop app reads a finished run from Sacrum: the tree of runs, each
  run's step executions, and what every execution ran with. Workflow edits made
  after the run must not change any of it.

  Scenario: Editing steps after a run does not rewrite its history
    Given a daemon with local API access
    And a child execute workflow that succeeds via mock claude
    And the child prompt names its task
    And a parent wait_children workflow with a work step
    And a parent task assigned to the parent workflow
    And 2 child tasks assigned to the child workflow
    When I orchestrate the parent task
    And I wait for all children to reach completion
    And I wait for the parent waiting execution to reach status "completed"
    Then the parent task has a completed step execution for the work step
    And the parent task is done
    When I read the parent run's history
    Then the history holds the parent run and both child runs
    And each child execution keeps the prompt rendered for its own task
    And evidence the waiting step cannot have is marked as not applicable
    When I edit the child prompt
    Then a new connection reads the same history
