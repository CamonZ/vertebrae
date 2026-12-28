Feature: Daemon fleet management
  Owners can enroll remote daemons, inspect their lifecycle state, re-issue
  one-time enrollment credentials, and remove daemon records.

  # The daemon suite's fleet_lifecycle.feature checks the requests, events and
  # stored records behind these pages. The DaemonsPage and DaemonInspector
  # component tests check grouping, search and what each field shows.

  Scenario: Register, rename, re-issue, and unregister a pending daemon
    Given the GUI is showing the daemon fleet
    When I register a uniquely named daemon
    Then the GUI should show an element with test id "daemon-enrollment-token-step" within 10 seconds
    When I click on the element with test id "daemon-enrollment-done"
    Then the registered daemon row should be visible within 15 seconds
    When I open the registered daemon inspector
    Then the GUI should show an element with test id "daemon-inspector-pending" within 5 seconds
    When I rename the registered daemon to a new unique name
    Then the renamed daemon row should be visible within 15 seconds
    And the GUI should show the renamed daemon in the inspector within 10 seconds
    When I click on the element with test id "daemon-inspector-reissue"
    Then the GUI should show an element with test id "daemon-enrollment-token-step" within 10 seconds
    And the GUI should show "Re-issue token" within 5 seconds
    When I click on the element with test id "daemon-enrollment-done"
    Then the GUI should not show an element with test id "daemon-enrollment-token-step" within 5 seconds
    When I click on the element with test id "daemon-inspector-delete-button"
    Then the GUI should show an element with test id "daemon-lifecycle-confirmation" within 5 seconds
    When I click on the element with test id "daemon-lifecycle-confirm-unregister"
    Then the daemon inspector should close within 10 seconds
    And the registered daemon row should disappear within 15 seconds

  Scenario: Consume live telemetry from an enrolled daemon
    Given the GUI is showing the daemon fleet
    When I register a uniquely named daemon
    And I reveal the registered daemon enrollment token
    And I click on the element with test id "daemon-enrollment-done"
    And I start the registered daemon
    Then the GUI should show "Active" within 15 seconds
    When I open the registered daemon inspector
    Then the GUI should show "0.1.0" within 15 seconds
