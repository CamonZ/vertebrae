Feature: Workflow editor writes
  The workflow editor saves workflows, steps, step transitions and routes
  through the daemon's local API. These scenarios send the same requests
  without a desktop app and read the result back with the CLI, which reaches
  Sacrum on its own.

  Scenario: A workflow's factory is assigned, replaced and cleared
    Given a daemon with local API access
    When I connect to the local API
    And I create the workflow "Delivery" in factory "Shared Factory" through the local API
    Then the CLI shows the workflow "Delivery" in factory "Shared Factory"
    When I move the workflow "Delivery" to factory "Other Factory" through the local API
    Then the CLI shows the workflow "Delivery" in factory "Other Factory"
    When I rename the workflow "Delivery" to "Shipping" through the local API
    Then the CLI shows the workflow "Shipping" in factory "Other Factory"
    When I clear the factory of the workflow "Shipping" through the local API
    Then the CLI shows the workflow "Shipping" in factory ""

  Scenario: Steps keep their harness and follow the order the editor saves
    Given a daemon with local API access
    When I connect to the local API
    And I create the workflow "Ordered" in factory "" through the local API
    And I add these steps to the workflow "Ordered" through the local API:
      | name   | harness |
      | Plan   | claude  |
      | Build  | codex   |
      | Review | claude  |
    Then the CLI lists these steps in the workflow "Ordered":
      | name   | harness |
      | Plan   | claude  |
      | Build  | codex   |
      | Review | claude  |
    When I change the harness of the step "Build" to "claude" through the local API
    And I change the harness of the step "Review" to "codex" through the local API
    And I reorder the steps to "Review, Plan, Build" with overlapping local API requests
    Then the CLI lists these steps in the workflow "Ordered":
      | name   | harness |
      | Review | codex   |
      | Plan   | claude  |
      | Build  | claude  |

  Scenario: Step transitions are added, removed and cleared
    Given a daemon with local API access
    When I connect to the local API
    And I create the workflow "Connected" with the steps "Plan, Build, Review" through the local API
    And I set the transitions of the step "Plan" to "Build, Review" through the local API
    And I set the transitions of the step "Build" to "Review" through the local API
    Then the CLI shows the step "Plan" leading to "Build, Review"
    When I set the transitions of the step "Plan" to "Build" through the local API
    Then the CLI shows the step "Plan" leading to "Build"
    When I set the transitions of the step "Plan" to "" through the local API
    Then the CLI shows the step "Plan" leading to ""
    And the CLI shows the step "Build" leading to "Review"

  Scenario: Removing one route leaves the others
    Given a daemon with local API access
    When I connect to the local API
    And I create the workflow "Source" in factory "" through the local API
    And I create the workflow "Deploy" with the steps "Prepare, Ship" through the local API
    And I create the workflow "Audit" in factory "" through the local API
    And I add a route from "Source" to "Audit" through the local API
    And I add a route labelled "green" from "Source" to the step "Ship" of "Deploy" through the local API
    Then the CLI lists these routes from the workflow "Source":
      | workflow | label | step |
      | Audit    |       |      |
      | Deploy   | green | Ship |
    When I remove the route from "Source" to "Audit" through the local API
    Then the CLI lists these routes from the workflow "Source":
      | workflow | label | step |
      | Deploy   | green | Ship |
    When I remove the route from "Source" to "Deploy" through the local API
    Then the CLI lists no routes from the workflow "Source"

  Scenario: The assigned task count matches the CLI until the workflow is deleted
    Given a daemon with local API access
    When I connect to the local API
    And I create the workflow "Retired" with the steps "Only" through the local API
    And I create the workflow "Kept" with the steps "Stay" through the local API
    And I add a route from "Retired" to "Kept" through the local API
    Then the local API and the CLI both count 0 tasks in the workflow "Retired"
    When I create 2 tasks in the workflow "Retired" via the CLI
    And I create 1 tasks in the workflow "Kept" via the CLI
    Then the local API and the CLI both count 2 tasks in the workflow "Retired"
    And the local API and the CLI both count 1 tasks in the workflow "Kept"
    When I delete the tasks of the workflow "Retired" via the CLI
    Then the local API and the CLI both count 0 tasks in the workflow "Retired"
    When I delete the workflow "Retired" through the local API
    Then the CLI lists the workflow "Kept" but not "Retired"
    And the CLI lists no routes in the project
    And the local API and the CLI both count 1 tasks in the workflow "Kept"

  Scenario: Invalid references are refused and change nothing
    Given a daemon with local API access
    When I connect to the local API
    And I create the workflow "Source" with the steps "Plan, Build" through the local API
    And I create the workflow "Foreign" with the steps "Elsewhere" through the local API
    And I set the transitions of the step "Plan" to "Build" through the local API
    And I add a route from "Source" to "Foreign" through the local API
    And another project has the workflow "Outside"
    Then the local API refuses these requests and the CLI sees no change:
      | request                                 | code         | message                             |
      | connect Plan to a step of Foreign       | sacrum_error | different_workflows                 |
      | connect Plan to a missing step          | sacrum_error | different_workflows                 |
      | add a step connected to Foreign         | sacrum_error | different_workflows                 |
      | add a step to a missing workflow        | sacrum_error | not_found                           |
      | update a missing step                   | sacrum_error | not_found                           |
      | update a missing workflow               | sacrum_error | not_found                           |
      | delete a missing workflow               | sacrum_error | not_found                           |
      | route Source to a missing workflow      | sacrum_error | to_workflow_id: does not exist      |
      | route Source to Outside                 | sacrum_error | must belong to the same project     |
      | route Foreign to a missing step         | sacrum_error | target_step_id: does not exist      |
      | route Source to Foreign again           | sacrum_error | transition already exists           |
      | remove a route Foreign does not have    | sacrum_error | No transition found                 |
      | update a workflow with a malformed ID   | bad_request  |                                     |
