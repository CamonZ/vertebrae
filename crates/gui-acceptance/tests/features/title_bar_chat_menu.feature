Feature: Title-bar chat menu
  Beside a page the title bar lists every open chat behind one count. The menu
  stays inside the window and scrolls, so each chat can be reached.

  Scenario: The chat menu stays usable as the window shrinks
    Given the GUI is showing the task list
    And 30 chats with long titles are open
    When I resize the window to 900 by 700
    And I click on the element with test id "chat-tabs-overflow"
    Then every item in the open chat menu can be reached inside the window
    When I resize the window to 560 by 360
    Then every item in the open chat menu can be reached inside the window
    When I press the "ArrowUp" key
    Then the last item in the chat menu should have visible keyboard focus
    When I resize the window to 480 by 260
    Then the last item in the chat menu should have visible keyboard focus
    When I press the "ArrowDown" key
    Then the first item in the chat menu should have visible keyboard focus
    When I press the "Escape" key
    Then the chat menu should be closed with focus back on its trigger
    When I click on the element with test id "chat-tabs-overflow"
    Then the first item in the chat menu should have visible keyboard focus
    When I press the "Enter" key
    Then the chat I last focused in the menu should be the selected tab
    # The side chat now covers part of this narrow page.
    When I click on the element with test id "chat-tabs-overflow"
    Then every item in the open chat menu can be reached inside the window

  Scenario: The Chat page's overflow menu opens the chosen chat
    Given the GUI is showing the task list
    And 30 chats with long titles are open
    When I click on the element with test id "sidebar-nav-chat"
    Then the GUI should show a button labelled "Collapse chat workspace" within 5 seconds
    When I click on the element with test id "chat-tabs-overflow"
    Then every item in the open chat menu can be reached inside the window
    When I press the "ArrowUp" key
    Then the last item in the chat menu should have visible keyboard focus
    # Fewer tabs fit now, so more chats join the open menu.
    When I resize the window to 700 by 400
    Then the last item in the chat menu should have visible keyboard focus
    And every item in the open chat menu can be reached inside the window
    When I press the "Enter" key
    Then the chat I last focused in the menu should be the selected tab
