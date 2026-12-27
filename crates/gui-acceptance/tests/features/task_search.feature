Feature: Task search
  The Tasks page and the Board search through the ⌘K palette. Which tasks a
  query finds is covered by taskSearch.property.test.tsx in crates/gui; these
  scenarios keep each launch button, live task data and opening a result.

  Scenario: Search tasks by description
    Given the GUI is showing the task list
    When I create a task with:
      | title       | GUI Description Search Target |
      | description | GUI description needle         |
    And I create a task with:
      | title       | GUI Description Search Miss |
      | description | Unrelated description       |
    Then the GUI should show "GUI Description Search Miss" within 10 seconds
    When I click on the element with test id "task-search-button"
    And I type "description needle" into the element with test id "command-palette-input"
    Then the command palette should list "GUI Description Search Target" within 10 seconds
    And the command palette should not list "GUI Description Search Miss" within 10 seconds
    When I press the "Enter" key
    Then the GUI should not show an element with test id "command-palette" within 5 seconds
    And the GUI element with test id "task-detail-panel" should contain text "GUI Description Search Target" within 5 seconds

  Scenario: Search board tasks by title
    Given I create a workflow with:
      | name          | Board Search Workflow |
      | kanban_column | Board Search Column   |
    And I create a step "Test Step" in the workflow "Board Search Workflow" via the CLI
    And the GUI is on the kanban board
    When I create a task with:
      | title | GUI Board Title Search Target |
      | workflow | Board Search Workflow |
    And I create a task with:
      | title | GUI Board Title Search Miss |
      | workflow | Board Search Workflow |
    Then the GUI should show "GUI Board Title Search Miss" within 10 seconds
    When I click on the element with test id "board-task-search-button"
    And I type "GUI Board Title Search Target" into the element with test id "command-palette-input"
    Then the command palette should list "GUI Board Title Search Target" within 10 seconds
    And the command palette should not list "GUI Board Title Search Miss" within 10 seconds
    When I press the "Enter" key
    Then the GUI should not show an element with test id "command-palette" within 5 seconds
    And the GUI element with test id "task-detail-panel" should contain text "GUI Board Title Search Target" within 5 seconds
