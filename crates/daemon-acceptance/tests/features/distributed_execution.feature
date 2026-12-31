Feature: Tickets distributed over two installations
  A desktop and a headless installation each have a home, a location and a
  checkout of the same project. The tickets of one epic run at the location
  they were placed at. The guide for this setup is
  docs/vtb-guide/distributed-tickets.md.

  Closing the desktop app during remote work needs the app itself and is
  covered by remote_run_observation.feature in the GUI suite.

  Scenario: Six sibling tickets run at their own locations within each limit
    Given a desktop and a headless installation of one project
    And the desktop runs at most 2 steps at once and the headless installation 1
    And an epic with 6 tickets that build in their own worktrees
    When I place tickets "1, 2, 5" at the desktop
    And I place tickets "3, 4, 6" at the headless installation
    And I start the epic
    Then 2 desktop builds and 1 headless build run while the other tickets wait
    When the builds may finish
    Then the epic and its tickets are completed
    And tickets "1, 2, 5" ran only at the desktop
    And tickets "3, 4, 6" ran only at the headless installation
    And the builds reached but never exceeded each limit
    And the desktop reads from the headless installation what ticket 3 built

  Scenario: A ticket waits for its unavailable location and never moves
    Given a desktop and a headless installation of one project
    And an epic with 2 tickets that build in their own worktrees
    And the builds may finish
    When I place tickets "1" at the desktop
    And I place tickets "2" at the headless installation
    And the headless installation goes offline
    Then ticket 2 is blocked at the headless installation because it is offline
    When I start the epic
    Then ticket 1 is completed while ticket 2 has not started
    When the headless installation comes back
    Then the epic and its tickets are completed
    And tickets "1" ran only at the desktop
    And tickets "2" ran only at the headless installation

  Scenario: A build no installation can do is refused before anything runs
    Given a desktop and a headless installation of one project
    And an epic with 1 ticket that builds in its own worktree
    And the builds may finish
    When I require "tool:xcode" for ticket 1
    Then ticket 1 is blocked at both installations because "tool:xcode" is missing
    When I try to start ticket 1
    Then the start is refused because of the requirements and nothing has run
    When I require "os:linux" for ticket 1
    And I try to start ticket 1
    Then ticket 1 is completed by one of the installations

  Scenario: An installation enrolled without a location gets no tickets
    Given a desktop installation and a headless one enrolled without a location
    And an epic with 2 tickets that build in their own worktrees
    And the builds may finish
    Then no ticket can be placed at the headless installation
    When I start the epic
    Then the epic and its tickets are completed
    And tickets "1, 2" ran only at the desktop
