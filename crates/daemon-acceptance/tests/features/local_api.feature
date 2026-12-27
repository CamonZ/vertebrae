Feature: Authenticated local API
  The daemon serves the desktop app over a loopback API protected by a
  credential that lasts one daemon process. These scenarios drive that API
  directly, without a desktop app or browser.

  Scenario: Sign-in and subscriptions are acknowledged and replies keep their request IDs
    Given a daemon with local API access
    When I connect to the local API
    Then the local API acknowledges the running daemon
    And every local API subscription is acknowledged
    When I create two tasks with overlapping local API requests
    Then each reply answers its own request when read in reverse order
    And the task events arrive in between later replies
    And each created task has exactly the title its request sent

  Scenario: A missing event fails its bounded wait without exposing credentials or content
    Given a daemon with local API access
    When I connect to the local API
    And I subscribe to realtime changes
    And I create a task and wait for its event
    And I wait 2 seconds for an event that never comes
    Then the wait fails on time and names the frames it saw
    And the failure contains no credential or task content

  Scenario: A restarted daemon needs its new credential
    Given a daemon with local API access
    When I connect to the local API
    And I subscribe to realtime changes
    And I restart the daemon
    Then the earlier connection is closed
    And the earlier endpoint is unreachable
    And the restarted daemon rejects the earlier credential
    When I connect to the local API
    Then the local API acknowledges the running daemon
    When I subscribe to realtime changes
    Then I create a task and wait for its event

  Scenario: Two daemon homes keep separate credentials, projects and lifetimes
    Given a daemon with local API access
    And a peer daemon with its own home and project
    Then each daemon rejects the other's credential
    And each daemon serves only its own project and identity
    When I remove the peer daemon
    Then the peer's home and endpoint are gone
    And the first daemon still answers
