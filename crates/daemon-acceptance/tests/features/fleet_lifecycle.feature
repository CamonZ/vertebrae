Feature: Daemon fleet lifecycle through the local API
  The Daemons page registers, renames, re-issues and unregisters daemons
  through the local API. These scenarios send the same requests, watch the
  events the page listens for, and compare every result with Sacrum.

  Scenario: A pending daemon is registered, renamed, re-issued and unregistered
    Given a daemon with local API access
    When I connect to the local API
    And I subscribe to realtime changes
    And I register a fleet daemon
    Then the fleet daemon is pending with one usable enrollment credential
    When I rename the fleet daemon
    Then an event and every fleet read carry the new name
    When I re-issue the fleet daemon's enrollment credential
    Then only the re-issued credential is usable
    When I unregister the fleet daemon
    Then an event reports the removal and no fleet read returns the daemon
    And the latest enrollment credential is refused
    And no daemon log contains an enrollment credential

  Scenario: A machine enrolled with a re-issued credential reports live telemetry
    Given a daemon with local API access
    When I connect to the local API
    And I subscribe to realtime changes
    And I register a fleet daemon
    And I re-issue the fleet daemon's enrollment credential
    Then the first enrollment credential is refused
    When I start the fleet daemon with its latest enrollment credential
    Then an event reports the fleet daemon active
    And every fleet read shows its startup telemetry
    When I unregister the fleet daemon
    Then an event reports the removal and no fleet read returns the daemon
    And no daemon log contains an enrollment credential
