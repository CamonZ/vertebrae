@colima
Feature: Machine and project setup using Docker on Colima without Podman
  All setup actions use visible UI controls. The runner supplies installed
  component binaries, Docker/Compose, and a real Colima socket, with no saved
  backend configuration or projects and no Podman executable.

  Scenario: A new user starts a local backend on Docker and creates a project
    Given the fresh Colima GUI is on machine setup
    Then I can select Docker in the visible container runtime control
    When I start the local backend from machine setup
    Then machine setup should finish within 600 seconds
    When I click on the element with test id "add-first-project"
    Then the setup form should stay above its footer in small windows
    When I choose the Colima project folder using the native dialog
    And I enter the Colima project name through the setup form
    Then the Create project button should be unobstructed
    When I click on the element with test id "project-phase-continue"
    Then the GUI should finish Colima project setup within 600 seconds
    When I click on the element with test id "ignition-enter"
    Then the Colima project should be selected in the sidebar
