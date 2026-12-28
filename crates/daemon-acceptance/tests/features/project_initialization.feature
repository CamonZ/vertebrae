Feature: Project initialization through the local API
  Adding a project in the desktop app initializes a directory and then selects
  the project, both through the local API. These scenarios send the same
  requests and read the results back from Sacrum and a new connection.

  Scenario: An initialized project exists in Sacrum and scopes requests once selected
    Given a daemon with local API access
    When I connect to the local API
    And I initialize a new project directory
    Then Sacrum holds the new project once and the daemon lists its directory
    And the scenario project is still selected
    When I select the new project
    Then a new connection reads the new project as the selected scope
    And a task created through the local API belongs only to the new project

  Scenario: Initializing again reuses the project and conflicting requests change nothing
    Given a daemon with local API access
    When I connect to the local API
    And I initialize a new project directory
    And I initialize the same directory again
    Then the existing project is reused
    And Sacrum holds the new project once and the daemon lists its directory
    When I initialize another directory under the same name
    Then the request is refused and no project is added
    When I initialize a directory that does not exist
    Then the request is refused and no project is added
