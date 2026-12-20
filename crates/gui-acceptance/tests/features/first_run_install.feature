@first_run
Feature: First-run machine setup installs the tools without asking
  On a clean machine (managed component links are absent and components are
  not on PATH) the app shows the machine setup checklist, which installs
  vtb, vtb-daemon, vtb-gate and vtb-scorer on its own. The backend is the
  only choice, and this machine already has one. These scenarios carry the
  first_run tag, so the harness REMOVES the managed symlinks before each
  scenario (all other scenarios restore the preinstalled component links).

  Scenario: A clean machine installs every tool and leaves machine setup
    Given the GUI is open on a clean machine
    Then the installed CLI binary "vtb" should exist on the filesystem
    And the installed CLI binary "vtb-daemon" should exist on the filesystem
    And the installed CLI binary "vtb-gate" should exist on the filesystem
    And the installed CLI binary "vtb-scorer" should exist on the filesystem
    And the GUI should leave machine setup within 30 seconds
