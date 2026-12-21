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
    And the first-project form should fit small windows
    When I choose the Colima project folder using the native dialog
    And I enter the Colima project name in the first-project form
    Then the Add project button should be unobstructed
    When I click on the element with test id "add-project-submit"
    Then the GUI should finish adding the Colima project within 600 seconds
    And the Colima project should be selected in the title bar
