Feature: Local chats belong to the project they were started in
  The desktop app starts, saves, replays and deletes chats through the daemon's
  local API. These scenarios switch between two projects while a reply is still
  on its way, and compare what the API returns with the provider's process, the
  account catalog and the saved transcript.

  Scenario Outline: A <harness> chat keeps its project when its reply arrives after a switch
    Given a daemon with local API access to two projects
    When I connect to the local API
    And I select the "first" project
    And I start a "<harness>" chat in the "first" project whose reply pauses halfway
    And I select the "second" project
    And I start a "<harness>" chat in the "second" project
    Then the "second" project's chat finishes while the "first" project's reply is paused
    When I release the paused reply
    Then the "first" project's chat finishes with its whole reply
    And no chat received another chat's events
    And each chat ran in its own project's directory
    When I rename and save both chats
    Then each project's history and account catalog list only its own chat
    When the provider has saved a transcript of each chat
    Then each saved chat replays its own conversation across pages
    When I delete the "first" project's chat
    Then only the "second" project's chat is left
    When I restart the daemon
    And I connect to the local API
    Then only the "second" project's chat is left
    And the "second" project's chat still replays

    Examples:
      | harness |
      | claude  |
      | codex   |

  Scenario: Task changes stay with their owning project across a switch
    Given a daemon with local API access to two projects
    When I connect to the local API
    And I subscribe to realtime changes
    And I create a task in the "first" project
    And I select the "second" project
    And I rename the "first" project's task
    And I create a task in the "second" project
    Then each task event names the project that owns the task
    And each selected project lists only its own task under its current title
