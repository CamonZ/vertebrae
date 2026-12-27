Feature: Local chat titles
  The daemon asks the chat's provider to name it, both when the desktop app
  requests a title and on its own after the first prompt. An unusable answer is
  an error or an empty title, never a made-up name, and never fails the chat.

  Scenario Outline: <harness> title requests report success, vague chats, empty output and failure
    Given a daemon with local API access to two projects
    When I connect to the local API
    And I select the "first" project
    Then a "<harness>" title request in the "second" project's directory has these outcomes:
      | provider    | outcome                                                                |
      | names it    | title "Split the parser" with confidence 0.9                           |
      | is unsure   | no title with confidence 0.1                                           |
      | says nothing | error "Title inference returned no output."                           |
      | fails       | error "<provider> title inference failed: title provider unavailable" |
    And a "<harness>" title request without a prompt fails before the provider starts

    Examples:
      | harness | provider |
      | claude  | Claude   |
      | codex   | Codex    |

  Scenario Outline: A new <harness> chat is named by the daemon
    Given a daemon with local API access to two projects
    When I connect to the local API
    And I start a "<harness>" chat in the "first" project that the provider names "Split the parser"
    Then the "first" project's chat finishes with its whole reply
    And the "first" project's chat is announced as "Split the parser"

    Examples:
      | harness |
      | claude  |
      | codex   |

  Scenario Outline: A <harness> chat works without a title when naming it <failure>
    Given a daemon with local API access to two projects
    When I connect to the local API
    And I start a "<harness>" chat in the "first" project whose naming <failure>
    Then the "first" project's chat finishes with its whole reply
    And the daemon reports the failed naming
    And the "first" project's chat has no announced title

    Examples:
      | harness | failure      |
      | claude  | says nothing |
      | claude  | fails        |
      | codex   | says nothing |
      | codex   | fails        |
