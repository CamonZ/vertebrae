Feature: Review anchors through the local API
  A review anchor pins the selected file version with a Git ref and follows the
  selected lines as the checkout changes. These scenarios run the daemon against
  real repositories and read refs and saved records back independently.

  Scenario: Git anchors follow the selected lines and retain the original snippet
    Given a daemon for a Git project with staged and unstaged edits
    When I connect to the local API
    And I subscribe to realtime changes
    And I capture a review anchor on the unstaged line
    Then the anchor retains the selected snippet and is saved with its conversation
    And capturing and mapping leave the staged and unstaged edits unchanged
    And the anchor follows its line through an uncommitted edit, a branch switch and a rebase
    And editing the line outdates the anchor but keeps its original snippet
    When I delete the review thread
    Then the acknowledged thread deletion releases its Git ref

  Scenario: Deleting the main conversation releases an anchor in a nested repository
    Given a daemon for a Git project with staged and unstaged edits
    When I connect to the local API
    And I subscribe to realtime changes
    And I capture a review anchor in a nested repository
    And I delete the main conversation
    Then the acknowledged thread deletion releases its Git ref

  Scenario: Review anchor creation requires a repository with a first commit
    Given a daemon for a project folder without a Git repository
    When I connect to the local API
    Then capturing a review anchor fails with "not_repository" and saves nothing
    When I initialize the Git repository without a commit
    Then capturing a review anchor fails with "unborn_head" and saves nothing
    And the failed captures wrote no Git objects
    When I make the first commit
    Then a capture for an unknown conversation is refused and saves nothing
    When I capture a review anchor on the unstaged line
    Then the anchor retains the selected snippet and is saved with its conversation
