Feature: Installations with a part of a project's repositories
  A project of several repositories is registered as the folder around them. A
  ticket that needs a repository runs only where it is checked out.

  Scenario: A missing repository keeps away only the tickets that need it
    Given a desktop with the repositories "market, gateway" and a headless installation with "market"
    And an epic with 3 tickets that build in the folder
    And tickets "1, 3" need the repository "gateway"
    And the builds may finish
    Then ticket 1 can start at the desktop but not at the headless installation without "gateway"
    And ticket 2 can start at both installations
    When I place tickets "2, 3" at the headless installation
    And I start the epic
    Then ticket 1 is completed while ticket 3 has not started
    And ticket 2 is completed while ticket 3 has not started
    When the repository "gateway" is cloned at the headless installation
    Then the epic and its tickets are completed
    And tickets "1" were built once in the folder at the desktop
    And tickets "2, 3" were built once in the folder at the headless installation

  Scenario: Tasks run where the ticket above them runs
    Given a desktop and a headless installation of one project
    And an epic with a ticket that has 2 tasks
    And the builds may finish
    When I place tickets "1" at the headless installation
    And I start the epic
    Then the epic and its tickets are completed
    And both tasks were built once in the checkout of the headless installation
