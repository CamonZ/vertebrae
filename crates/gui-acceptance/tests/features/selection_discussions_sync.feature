@selection_discussions
Feature: Synchronize review threads between GUI processes
  Scenario: Deleting the main chat clears its discussion from an open file in both GUI processes
    Given a file is open beside a drafted main conversation
    When I select code in the open file
    And I ask about that selection and follow up
    Then deleting the main chat removes the discussion in both GUI processes
