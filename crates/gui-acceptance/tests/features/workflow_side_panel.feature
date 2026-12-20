Feature: Workflow side panel
  The workflow side panel creates and edits a workflow, its steps, step
  transitions and routes; every change is persisted in Sacrum and visible
  through the CLI.

  Scenario: A workflow created with three steps in the GUI matches the CLI
    Given the GUI is on the pipeline view
    And I select factory "No Factory"
    When I click on the element with test id "atlas-new-workflow"
    And I type "Side Panel Created" into the element with test id "workflow-draft-name"
    And I set the "Factory" field to "Side Panel Factory" in the element with test id "workflow-draft-panel"
    And I click on the element with test id "workflow-draft-create"
    Then the GUI element with test id "workflow-panel" should contain text "Side Panel Created" within 10 seconds
    When I add the step "Plan" in the open workflow panel
    And I add the step "Build" in the open workflow panel
    And I add the step "Review" in the open workflow panel
    Then the open workflow panel should list the steps "Plan, Build, Review" within 5 seconds
    And the workflow "Side Panel Created" should have the steps "Plan, Build, Review" via the CLI
    And the workflow "Side Panel Created" should have factory "Side Panel Factory" via the CLI
    And the "Factory" field in the element with test id "workflow-properties" should show "Side Panel Factory" within 5 seconds

  Scenario: The Atlas canvas opens the same workflow and edits made there persist
    Given I create a workflow with:
      | name         | Side Panel Canvas  |
      | factory_name | Side Panel Canvas Factory |
    And I create a step "Draft" in the workflow "Side Panel Canvas" via the CLI
    And the GUI is on the pipeline view
    And I select factory "Side Panel Canvas Factory"
    When I click on the element with test id "workflow-station-Side Panel Canvas"
    Then the GUI element with test id "workflow-panel" should contain text "Side Panel Canvas" within 10 seconds
    And the open workflow panel should list the steps "Draft" within 10 seconds
    When I set the "Factory" field to "" in the element with test id "workflow-properties"
    Then the "Factory" field in the element with test id "workflow-properties" should show "No factory" within 10 seconds
    And the workflow "Side Panel Canvas" should have factory "" via the CLI

  Scenario: Reordering steps in the panel changes their order in the CLI
    Given I create a workflow with:
      | name | Side Panel Reorder |
    And I create the steps "Plan, Build, Review" in order in the workflow "Side Panel Reorder" via the CLI
    And the GUI is on the pipeline view
    And I select factory "No Factory"
    When I click on the element with test id "workflow-station-Side Panel Reorder"
    Then the open workflow panel should list the steps "Plan, Build, Review" within 10 seconds
    When I move the step "Review" up in the open workflow panel
    Then the workflow "Side Panel Reorder" should have the steps "Plan, Review, Build" via the CLI
    When I move the step "Review" up in the open workflow panel
    Then the open workflow panel should list the steps "Review, Plan, Build" within 10 seconds
    And the workflow "Side Panel Reorder" should have the steps "Review, Plan, Build" via the CLI
    When I move the step "Plan" down in the open workflow panel
    Then the open workflow panel should list the steps "Review, Build, Plan" within 10 seconds
    And the workflow "Side Panel Reorder" should have the steps "Review, Build, Plan" via the CLI

  Scenario: The transition picker offers only steps of the same workflow and removals persist
    Given I create a workflow with:
      | name | Side Panel Transitions |
    And I create the steps "Plan, Build, Review" in order in the workflow "Side Panel Transitions" via the CLI
    And I create a workflow "Side Panel Foreign" via the CLI
    And I create a step "Foreign Step" in the workflow "Side Panel Foreign" via the CLI
    And the GUI is on the pipeline view
    And I select factory "No Factory"
    When I click on the element with test id "workflow-station-Side Panel Transitions"
    And I open the step "Plan" from the open workflow panel
    And I edit the open step
    Then the step editor should offer transitions to exactly "Build, Review"
    When I add a transition to "Build" in the step editor
    And I add a transition to "Review" in the step editor
    And I save the open step
    Then the step "Plan" of workflow "Side Panel Transitions" should transition to "Build, Review" via the CLI
    When I edit the open step
    And I remove the transition to "Review" in the step editor
    And I save the open step
    Then the step "Plan" of workflow "Side Panel Transitions" should transition to "Build" via the CLI

  Scenario: Routes added and removed in the panel are persisted
    Given I create a workflow "Side Panel Route Target" via the CLI
    And I create a workflow "Side Panel Route Source" via the CLI
    And the GUI is on the pipeline view
    And I select factory "No Factory"
    When I click on the element with test id "workflow-station-Side Panel Route Source"
    And I add a route to "Side Panel Route Target" in the open workflow panel
    Then the GUI element with test id "workflow-route-out" should contain text "Side Panel Route Target" within 10 seconds
    And the workflow "Side Panel Route Source" should route to "Side Panel Route Target" via the CLI
    When I remove the route to "Side Panel Route Target" in the open workflow panel
    Then the GUI should not show an element with test id "workflow-route-out" within 10 seconds
    And the workflow "Side Panel Route Source" should route to "" via the CLI

  Scenario: Deleting a workflow shows its assigned task count before confirming
    Given I create a workflow with:
      | name | Side Panel Delete |
    And I create a step "Only Step" in the workflow "Side Panel Delete" via the CLI
    And I create a task with:
      | title    | Side panel delete task |
      | workflow | Side Panel Delete      |
    And the GUI is on the pipeline view
    And I select factory "No Factory"
    When I click on the element with test id "workflow-station-Side Panel Delete"
    And I click on the element with test id "workflow-more-actions"
    And I click on the element with test id "workflow-delete"
    Then the GUI element with test id "workflow-delete-task-count" should contain text "1 task is assigned to this workflow" within 10 seconds
    And the "Confirm Delete" button in the element with test id "workflow-delete-confirmation" should be disabled
    When I click the "Cancel" button in the element with test id "workflow-delete-confirmation"
    And I delete the task via the CLI
    And I click on the element with test id "workflow-more-actions"
    And I click on the element with test id "workflow-delete"
    Then the GUI element with test id "workflow-delete-task-count" should contain text "No tasks are assigned to this workflow." within 10 seconds
    When I click the "Confirm Delete" button in the element with test id "workflow-delete-confirmation"
    Then the GUI should not show an element with test id "workflow-panel" within 10 seconds
    And the workflow "Side Panel Delete" should not exist via the CLI
