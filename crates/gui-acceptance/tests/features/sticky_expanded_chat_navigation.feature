Feature: Sticky expanded chat navigation
  Page destinations hide the expanded chat without closing its session, and
  the Chat rail destination brings it back.

  Scenario: Page destinations hide expanded chat and Chat restores it
    Given the GUI is showing the task list
    When I click on the element with test id "local-chat-launcher"
    Then the GUI should show "New Chat" within 5 seconds
    When I expand the chat workspace
    And I press the "Meta+1" key
    Then the GUI should not show an element with test id "chat-window-manager" within 5 seconds
    And the URL should contain "/attention"
    When I press the "Meta+5" key
    Then the GUI should show a button labelled "Collapse chat workspace" within 5 seconds
    And the GUI should show "New Chat" within 5 seconds
    When I click on the element with test id "sidebar-nav-tasks"
    Then the GUI should not show an element with test id "chat-window-manager" within 5 seconds
    When I click on the element with test id "sidebar-nav-chat"
    Then the GUI should show a button labelled "Collapse chat workspace" within 5 seconds

  Scenario: Settings opens from its shortcut and hides expanded chat
    Given the GUI is showing the task list
    When I click on the element with test id "local-chat-launcher"
    Then the GUI should show "New Chat" within 5 seconds
    When I expand the chat workspace
    And I press the "Meta+Comma" key
    Then the URL should contain "/settings"
    And the GUI should not show an element with test id "chat-window-manager" within 5 seconds
