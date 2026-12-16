Feature: Fresh chats follow the top project
  A fresh chat started from the chat history must use the directory of the
  project selected in the top switcher, without losing other project
  conversations.

  @multi_project
  Scenario: Claude fresh chats use each selected project's directory
    Given the GUI is showing the task list
    When I click on the element with test id "local-chat-launcher"
    Then the GUI should show "New Chat" within 5 seconds
    When I type "seed primary project chat" into the element with test id "local-chat-composer"
    And I press the "Enter" key
    Then the GUI should show "local-chat-acceptance reply" within 10 seconds
    When I click on the element with title "Close chat panel"
    And I click on the element with test id "topbar-breadcrumb-project"
    And I switch to the second project
    And I click on the element with test id "local-chat-launcher"
    Then the GUI should show "New Chat" within 5 seconds
    When I type "seed second project chat" into the element with test id "local-chat-composer"
    And I press the "Enter" key
    Then the GUI should show "local-chat-acceptance reply" within 10 seconds
    When I open the chat history
    Then the local chat history drawer should show the "second" project within 5 seconds
    When I click on the element with title "Start fresh local chat"
    Then the active local chat should use the "second" project directory within 5 seconds
    When I type "hello from second project" into the element with test id "local-chat-composer"
    And I press the "Enter" key
    Then the GUI should show "local-chat-acceptance reply" within 10 seconds
    When I click on the element with test id "topbar-breadcrumb-project"
    And I return to the primary project
    Then the local chat history drawer should show the "primary" project within 5 seconds
    When I click on the element with title "Start fresh local chat"
    Then the active local chat should use the "primary" project directory within 5 seconds
    When I type "hello from primary project" into the element with test id "local-chat-composer"
    And I press the "Enter" key
    Then the GUI should show "local-chat-acceptance reply" within 10 seconds

  Scenario: Codex fresh chat keeps the selected project active
    Given the GUI is showing the task list
    When I click on the element with test id "local-chat-launcher"
    Then the GUI should show "New Chat" within 5 seconds
    When I type "seed codex project chat" into the element with test id "local-chat-composer"
    And I press the "Enter" key
    Then the GUI should show "local-chat-acceptance reply" within 10 seconds
    When I open the chat history
    And I click on the element with title "Start fresh local chat"
    Then the active local chat should use the "primary" project directory within 5 seconds
    When I choose local chat provider "openai"
    Then the local chat provider should be "openai" within 5 seconds
    When I type "hello from codex project" into the element with test id "local-chat-composer"
    And I press the "Enter" key
    Then the active local chat should use the "primary" project directory within 10 seconds
