@selection_discussions
Feature: Track review thread anchors through file edits
  Scenario: Git anchors follow the selected lines and retain the original snippet
    Given a Changes selection fixture is open beside a drafted main conversation
    When a review anchor encounters working-tree edits, commits, a branch switch and a rebase
    Then acknowledged review thread deletes release their Git refs

  Scenario: Review anchor creation requires a repository with a first commit
    When review anchors are requested before and after the first Git commit

  Scenario: A live discussion moves with its lines and shows stale context after an edit
    Given a Changes selection fixture is open beside a drafted main conversation
    When I select fixture code with the real diff renderer
    And I ask about that selection and follow up
    Then the discussion follows shifted lines and shows the original snippet when edited

  Scenario: The outdated note survives collapsing the thread and restarting the GUI
    Given a Changes selection fixture is open beside a drafted main conversation
    When I select fixture code with the real diff renderer
    And I ask about that selection and follow up
    Then the discussion follows shifted lines and shows the original snippet when edited
    When I ask an outdated follow-up and collapse the discussion
    Then the captured discussion has a resumable catalog entry
    When I restart the GUI application
    Then the outdated discussion resumes without repeating the note

  Scenario: Inline Ask becomes available on both surfaces after the first commit
    Given an unborn Git checkout is open with a recorded tool patch
    Then Changes and tool patches offer inline Ask only after the first commit

  Scenario: A discussion can anchor on an unchanged line in a full file
    Given a Changes selection fixture is open beside a drafted main conversation
    When I discuss unchanged lines in the full file
    Then the full-file discussion reopens at its saved range
    And I can still type and save edits in the full file
