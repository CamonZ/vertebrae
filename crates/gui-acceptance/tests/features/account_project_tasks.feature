@multi_project
Feature: Account task events stay with their owning project

  Scenario: Interleaved updates across a project switch keep the same webview
    Given the GUI is showing the task list
    When I create a task "Primary task before switch" via the CLI
    Then the GUI should show "Primary task before switch" within 10 seconds
    When I mark the current webview
    And I click on the element with test id "topbar-breadcrumb-project"
    And I switch to the second project
    And I update the task title to "Renamed in the background" via the CLI
    And I create a task "Visible second project task" in the second project
    Then the GUI should show "Visible second project task" within 10 seconds
    And the GUI should not show "Renamed in the background" within 5 seconds
    When I click on the element with test id "topbar-breadcrumb-project"
    And I return to the primary project
    Then the GUI should show "Renamed in the background" within 10 seconds
    And the GUI should not show "Visible second project task" within 5 seconds
    And the marked webview is still open

  Scenario: Switching projects during a gate chat lets the original conversation and run finish
    Given the daemon is running for the project
    And I create a workflow with:
      | name | Cross Project Gate |
    And I create a step "draft" in the workflow "Cross Project Gate" via the CLI
    And I create a reviewed draftable human_input step "approve" with question "Approve {{ task.title }}?" and artifact "approval" in the workflow "Cross Project Gate" via the CLI
    And the GUI is showing the task list
    When I create a task with:
      | title    | Primary gate task  |
      | workflow | Cross Project Gate |
    And I transition the task to step "approve" via the CLI
    And I start the task workflow via the CLI
    And I open the created task's run in the chat
    Then the human_input gate should offer Resolve within 15 seconds
    When I configure a gate chat reply that pauses between chunks
    And I click on the element with test id "human-input-gate-resolve"
    Then the GUI should show "Beginning primary review" within 10 seconds
    When I click on the element with test id "chat-tabs-expand"
    And I click on the element with test id "topbar-breadcrumb-project"
    And I switch to the second project
    And I release the gate chat reply
    Then the local conversation should show "Beginning primary review and finishing it" exactly once within 30 seconds
    When I set the waiting gate's draft to '{"approved":true,"reason":"Verified from the second project"}' via the CLI
    And I submit the waiting gate's draft via the CLI
    Then the GUI should show "Gate closed" within 20 seconds
    And the original gate run should complete
    When I click on the element with test id "chat-tabs-switcher"
    And I click on the element containing text "Primary gate task"
    Then the GUI should show an element with title "Run status: completed" within 10 seconds
    When I click on the element with test id "chat-tabs-switcher"
    And I click on the element containing text "Resolve approve"
    When I click on the element with test id "topbar-breadcrumb-project"
    And I return to the primary project
    Then the local conversation should show "Beginning primary review and finishing it" exactly once within 10 seconds

  Scenario: A conversation shows its owning task's live title while another project is selected
    Given the GUI is showing the task list
    And the following entity conversations exist:
      | entity        | level  | parent | chat           | completed |
      | Original name | ticket | -      | Primary review | no        |
    When I click on the element with test id "topbar-breadcrumb-project"
    And I switch to the second project
    And I update the task title to "Title at startup" via the CLI
    And I restart the GUI application
    Then the second project is selected
    When I click on the element with test id "topbar-breadcrumb-project"
    And I return to the primary project
    And I open the entity conversation browser
    Then the conversation browser should contain this hierarchy:
      | path          | chats          |
      | Title at startup | Primary review |
    When I update the task title to "Renamed during review" via the CLI
    Then the conversation browser should contain this hierarchy:
      | path                  | chats          |
      | Renamed during review | Primary review |
