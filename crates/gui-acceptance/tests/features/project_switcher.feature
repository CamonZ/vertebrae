@multi_project
Feature: Title-bar project switcher
  The project name in the title bar opens a search palette that lists the
  known projects and offers an "add project" action. ⌘O or a click on the
  name opens it, Escape closes it, choosing a non-active project switches to it
  and closes the palette, and choosing the active project just closes it.

  These scenarios are tagged @multi_project so the harness provisions a SECOND
  project (registered with the daemon but not selected) — the palette reads
  the projects via getProjects() on open, so the second project appears as a
  switchable entry.

  # The daemon suite's project_initialization.feature covers the project
  # initialization requests, local_backend_podman_setup.feature loads the app on
  # a newly initialized project, and local_backend_colima.feature and the
  # AddProjectPanel component tests cover the form.

  Background:
    Given the GUI is showing the task list

  Scenario: Opening the switcher lists projects and the add-project action
    When I click on the element with test id "topbar-breadcrumb-project"
    Then the GUI should show an element with test id "project-switcher" within 10 seconds
    And the GUI should show an element with test id "project-switcher-add" within 5 seconds

  Scenario: ⌘O opens the switcher and Escape closes it
    When I press the "Meta+O" key
    Then the GUI should show an element with test id "project-switcher" within 10 seconds
    When I press the "Escape" key
    Then the GUI should not show an element with test id "project-switcher" within 5 seconds

  Scenario: Switching to the second project changes the active project and closes the switcher
    When I click on the element with test id "topbar-breadcrumb-project"
    Then the GUI should show an element with test id "project-switcher" within 10 seconds
    When I switch to the second project
    Then the GUI should not show an element with test id "project-switcher" within 5 seconds
    And the second project is the active project within 10 seconds

  Scenario: Choosing the active project closes the switcher without switching
    When I click on the element with test id "topbar-breadcrumb-project"
    Then the GUI should show an element with test id "project-switcher" within 10 seconds
    When I click the active project entry
    Then the GUI should not show an element with test id "project-switcher" within 5 seconds
