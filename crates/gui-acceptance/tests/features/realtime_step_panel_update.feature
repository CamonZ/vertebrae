Feature: Real-time step detail panel updates
  When a step is modified via the CLI, its open detail panel should reflect
  the changes in real-time without requiring a page reload.

  Scenario: Step name update reflects in open step detail panel
    Given I create a workflow with:
      | name | Step Panel Workflow |
    And I create a step "Original Step Name" in the workflow "Step Panel Workflow" via the CLI
    And the GUI is on the pipeline view
    And I select factory "No Factory"
    And I open workflow "Step Panel Workflow" in the Graph
    Then the GUI should show an element with test id "step-node-Original Step Name" within 5 seconds
    When I click on the element with test id "step-node-Original Step Name"
    Then the GUI should show an element with test id "step-detail-id" within 5 seconds
    When I update the step name to "Updated Step Name" via the CLI
    Then the GUI should show "Updated Step Name" within 10 seconds

  Scenario: Human input step type renders in open step detail panel
    Given I create a workflow with:
      | name | Human Input Step Panel Workflow |
    And I create a step "Approval Gate" with type "human_input" in the workflow "Human Input Step Panel Workflow" via the CLI
    And the GUI is on the pipeline view
    And I select factory "No Factory"
    And I open workflow "Human Input Step Panel Workflow" in the Graph
    Then the GUI should show an element with test id "step-node-Approval Gate" within 10 seconds
    When I click on the element with test id "step-node-Approval Gate"
    Then the GUI should show an element with test id "step-detail-id" within 5 seconds
    And the GUI element with test id "step-type-badge" should have text "Human input" within 5 seconds

  Scenario: Execute step type renders its Rhai script and output schema in the detail panel
    Given I create a workflow with:
      | name | Execute Step Panel Workflow |
    And I create a step "Rhai Transform" with type "execute" in the workflow "Execute Step Panel Workflow" via the CLI
    And the GUI is on the pipeline view
    And I select factory "No Factory"
    And I open workflow "Execute Step Panel Workflow" in the Graph
    Then the GUI should show an element with test id "step-node-Rhai Transform" within 10 seconds
    When I click on the element with test id "step-node-Rhai Transform"
    Then the GUI should show an element with test id "step-detail-id" within 5 seconds
    And the GUI element with test id "step-type-badge" should have text "Run command" within 5 seconds
    And the GUI should show an element with test id "execute-script-section" within 5 seconds
    And the highlighted Rhai script should contain "result" within 5 seconds
    And the GUI should show "Output schema" within 5 seconds

  Scenario: The provider picked in the GUI step editor sets the saved harness
    Given I create a workflow with:
      | name | Step Harness Panel Workflow |
    And the GUI is on the pipeline view
    And I select factory "No Factory"
    Then the GUI should show an element with test id "workflow-station-Step Harness Panel Workflow" within 5 seconds
    When I click on the element with test id "workflow-station-Step Harness Panel Workflow"
    Then the GUI should show an element with test id "workflow-panel" within 5 seconds
    When I create a step "Harness Panel Step" with provider "openai" in the open workflow panel
    And I open the step "Harness Panel Step" from the open workflow panel
    Then the GUI element with test id "step-harness-value" should have text "Codex" within 10 seconds
    When I set the selected step provider to "anthropic"
    Then the GUI element with test id "step-harness-value" should have text "Claude" within 10 seconds
