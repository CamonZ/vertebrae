@podman
Feature: Preserve GUI-managed container provider identity
  The isolated acceptance runner provides a real rootless Podman engine and a
  podman-compose provider. Tauri commands run with poisoned inherited
  targeting variables so success also proves that saved local targets win.

  Background:
    Given the runner has Podman Compose and no Docker tooling

  Scenario: A saved installation cannot silently switch to Docker
    Given a fresh GUI-managed Podman backend
    When I request Docker for the saved Podman backend through the GUI command
    Then the backend command should fail with "another container runtime"
    And the Podman database sentinel and token should be unchanged

  Scenario: Changed rootless storage identity is refused before mutation
    Given a fresh GUI-managed Podman backend
    When the saved Podman storage identity changes
    And I reopen the saved Podman backend through the GUI command
    Then the backend command should fail with "storage identity changed"
    And the Podman database sentinel and token should be unchanged

  Scenario: A saved Docker Compose provider is never silently replaced
    Given a fresh GUI-managed Podman backend
    When the saved provider is a missing legacy Docker Compose installation
    And I reopen the saved Podman backend through the GUI command
    Then the backend command should fail with "saved docker-compose provider is missing"
    And the Podman database sentinel and token should be unchanged
