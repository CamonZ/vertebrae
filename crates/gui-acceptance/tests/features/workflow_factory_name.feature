Feature: Workflow factory name in the GUI
  Workflow factory names should be visible and editable in the workflow side panel.

  Scenario: Factory name appears and can be cleared in the workflow panel
    Given I create a workflow with:
      | name         | Factory GUI Workflow |
      | factory_name | Shared Factory       |
    And the GUI is on the pipeline view
    And I select factory "Shared Factory"
    Then the GUI should show an element with test id "workflow-station-Factory GUI Workflow" within 5 seconds
    When I click on the element with test id "workflow-station-Factory GUI Workflow"
    Then the GUI should show an element with test id "workflow-panel" within 5 seconds
    And the "Factory" field in the element with test id "workflow-properties" should show "Shared Factory" within 5 seconds
    When I set the "Factory" field to "" in the element with test id "workflow-properties"
    Then the "Factory" field in the element with test id "workflow-properties" should show "No factory" within 10 seconds
    And the workflow "Factory GUI Workflow" should have factory "" via the CLI
    # The open panel covers part of the canvas; close it to reach the station.
    When I press the "Escape" key
    And I select factory "No Factory"
    And I click on the element with test id "workflow-station-Factory GUI Workflow"
    Then the "Factory" field in the element with test id "workflow-properties" should show "No factory" within 10 seconds
