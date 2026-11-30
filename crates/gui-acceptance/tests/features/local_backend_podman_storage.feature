@podman
Feature: Protect GUI-managed Podman database storage
  The isolated acceptance runner provides a real rootless Podman engine and a
  podman-compose provider. Tauri commands run with poisoned inherited
  targeting variables so success also proves that saved local targets win.

  Background:
    Given the runner has Podman Compose and no Docker tooling

  Scenario: A lost database volume is not recreated or reseeded
    Given a fresh GUI-managed Podman backend
    When the managed Podman database volume is removed
    And I reopen the saved Podman backend through the GUI command
    Then the backend command should fail with "database volume is missing"
    And the lost Podman database volume should remain absent
