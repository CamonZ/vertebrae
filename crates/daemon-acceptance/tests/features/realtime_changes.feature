Feature: Realtime changes agree with fresh reads
  The desktop app applies realtime events to what it already shows and reads
  again when it cannot. These scenarios subscribe before each change, wait for
  the event of that project and entity, and then read the state back through the
  daemon and the CLI.

  Scenario: Task changes reach subscribers and pipeline counts
    Given a daemon with local API access
    And a workflow with the steps "First" and "Second"
    When I connect to the local API
    And I subscribe to realtime changes
    Then the pipeline counts 0 tasks at "First" and 0 at "Second"
    When I create a task in the workflow via the CLI
    Then a task "Created" event carries the task as fresh reads return it
    And the pipeline counts 1 task at "First" and 0 at "Second"
    When I change the task title via the CLI
    Then a task "Updated" event carries the task as fresh reads return it
    And the pipeline counts 1 task at "First" and 0 at "Second"
    When I move the task to "Second" via the CLI
    Then a task move event goes from "First" to "Second"
    And the pipeline counts 0 tasks at "First" and 1 at "Second"
    When I delete the task via the CLI
    Then a task "Deleted" event arrives and fresh reads no longer find the task
    And the pipeline counts 0 tasks at "First" and 0 at "Second"

  Scenario: A task deleted through the local API is gone for every reader
    Given a daemon with local API access
    And a workflow with the steps "First" and "Second"
    When I connect to the local API
    And I subscribe to realtime changes
    And I create a task in the workflow via the CLI
    Then a task "Created" event carries the task as fresh reads return it
    When I delete the task through the local API
    Then a task "Deleted" event arrives and fresh reads no longer find the task
    And the pipeline counts 0 tasks at "First" and 0 at "Second"

  Scenario: Workflow and step changes reach subscribers
    Given a daemon with local API access
    When I connect to the local API
    And I subscribe to realtime changes
    And I create a workflow with a kanban column via the CLI
    Then a workflow "Created" event carries the workflow as fresh reads return it
    When I change the workflow name and kanban column via the CLI
    Then a workflow "Updated" event carries the workflow as fresh reads return it
    When I add a step to the workflow via the CLI
    Then a step "Created" event carries the step as fresh reads return it
    When I rename the step via the CLI
    Then a step "Updated" event carries the step as fresh reads return it
    When I delete the workflow step via the CLI
    Then a step "Deleted" event arrives and fresh reads no longer find the step
    When I delete the workflow via the CLI
    Then a workflow "Deleted" event arrives and fresh reads no longer find the workflow

  Scenario: Stopping a run updates its controls and the active count
    Given a daemon with local API access
    And a workflow with one inference step
    And a task assigned to the workflow
    When the mock is scripted to sleep 60000 milliseconds
    And I connect to the local API
    And I subscribe to realtime changes
    Then the pipeline counts 0 active runs at the run step
    When I start a TaskRun for the task
    Then a run event with status "executing" offers to stop the run
    And fresh reads find the run active and "executing"
    And the pipeline counts 1 active run at the run step
    When I stop the TaskRun via the CLI
    Then a run event with status "stopped" offers to start a run
    And fresh reads find the run ended and "stopped"
    And the pipeline counts 0 active runs at the run step

  Scenario: A finished run leaves no active count behind
    Given a daemon with local API access
    And a workflow with one inference step
    And the run step transitions to finish
    And a task assigned to the workflow
    When the mock is scripted to succeed with full metrics
    And I connect to the local API
    And I subscribe to realtime changes
    And I start a TaskRun for the task
    Then a run event with status "executing" offers to stop the run
    And a run event with status "completed" ends the run
    And fresh reads find the run ended and "completed"
    And the pipeline counts 0 active runs at the run step

  Scenario: Changes missed while Sacrum was unreachable are found after the resync event
    Given a daemon that reaches Sacrum over a link I can cut
    And a workflow with the steps "First" and "Second"
    When I connect to the local API
    And I subscribe to realtime changes
    And I create a task in the workflow via the CLI
    Then a task "Created" event carries the task as fresh reads return it
    When the link to Sacrum is cut
    And I change the task title via the CLI
    And the link to Sacrum is restored
    Then a resync event arrives and fresh reads return the changed task
    When I change the task title via the CLI
    Then a task "Updated" event carries the task as fresh reads return it

  Scenario: A client that reconnects reads what it missed and receives later changes
    Given a daemon with local API access
    And a workflow with the steps "First" and "Second"
    When I connect to the local API
    And I subscribe to realtime changes
    And I create a task in the workflow via the CLI
    Then a task "Created" event carries the task as fresh reads return it
    When I disconnect from the local API
    And I change the task title via the CLI
    And I connect to the local API
    And I subscribe to realtime changes
    Then fresh reads return the changed task
    When I change the task title via the CLI
    Then a task "Updated" event carries the task as fresh reads return it

  Scenario: Events and reads keep two projects apart
    Given a daemon that serves two projects
    When I connect to the local API
    And I subscribe to realtime changes
    And I create the same workflow and task in both projects via the CLI
    Then each project's events name that project and its own entities
    And fresh reads of each project return only its own entities
    When I change the task title in the project that is not selected
    Then only that project's task has an update event and a new title
