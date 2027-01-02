Feature: Tickets that depend on work from another installation
  A ticket that depends on another one starts only where it can read that
  ticket's work: on the machine that did it, or wherever its published commits
  were fetched. Nothing is committed, pushed or fetched for the owner. The guide
  is docs/vtb-guide/distributed-tickets.md.

  Scenario: Independent work goes on while a dependent ticket waits
    Given a desktop and a headless installation of one project, whose connection can be cut
    And an epic with 3 tickets that build in their own worktrees
    And ticket 2 depends on ticket 1
    When I place tickets "1" at the headless installation
    And I place tickets "3" at the desktop
    And I start the epic
    And the build of ticket 3 may finish
    Then ticket 3 is completed while ticket 2 has not started
    When the headless installation loses its connection while it builds ticket 1
    And the builds may finish
    Then ticket 1 is built without a connection while ticket 2 has not started
    When the headless installation is connected again
    Then the epic and its tickets are completed
    And tickets "1, 2" ran only at the headless installation
    And tickets "3" ran only at the desktop

  Scenario: Unpublished work holds back a ticket on another machine
    Given a desktop and a headless installation of one project
    And an epic with 2 tickets that build in their own worktrees
    And ticket 2 depends on ticket 1
    And the builds may finish
    When I place tickets "1" at the headless installation
    And I place tickets "2" at the desktop
    And I start the epic
    Then ticket 2 waits at the desktop for the unpublished work of ticket 1
    When the desktop installation restarts
    Then ticket 2 waits at the desktop for the unpublished work of ticket 1
    When I publish what ticket 1 built
    Then ticket 2 waits at the desktop for the commit of ticket 1
    And nobody but me wrote to the repositories
    When I fetch the published commits at the desktop
    Then the epic and its tickets are completed
    And tickets "1" ran only at the headless installation
    And tickets "2" ran only at the desktop
    And ticket 2 was built from the work of tickets "1"

  Scenario: A ticket with two prerequisites waits for a machine that can read both
    Given a desktop and a headless installation of one project
    And an epic with 3 tickets that build in their own worktrees
    And ticket 3 depends on ticket 1
    And ticket 3 depends on ticket 2
    And the builds may finish
    When I place tickets "1" at the desktop
    And I place tickets "2" at the headless installation
    And I start the epic
    Then ticket 3 waits at the desktop for the unpublished work of ticket 2
    And ticket 3 waits at the headless installation for the unpublished work of ticket 1
    When I publish what ticket 1 built
    And I publish what ticket 2 built
    And I fetch the published commits at the headless installation
    Then the epic and its tickets are completed
    And tickets "2, 3" ran only at the headless installation
    And ticket 3 was built from the work of tickets "1, 2"

  Scenario: Order and artifacts need no files from the other machine
    Given a desktop and a headless installation of one project
    And an epic with 3 tickets that build in their own worktrees
    And ticket 2 depends on ticket 1 only for the order
    And ticket 3 depends on ticket 1 for its artifact "report"
    And the builds may finish
    When I place tickets "1" at the headless installation
    And I place tickets "2, 3" at the desktop
    And I start the epic
    Then ticket 2 is completed while ticket 3 has not started
    And ticket 3 waits at the desktop for the artifact "report" of ticket 1
    When I attach the artifact "report" to ticket 1
    Then the epic and its tickets are completed
    And tickets "1" ran only at the headless installation
    And tickets "2, 3" ran only at the desktop
    And nobody but me wrote to the repositories
