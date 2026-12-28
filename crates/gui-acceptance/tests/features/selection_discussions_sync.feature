@selection_discussions
Feature: Synchronize review threads between GUI processes
  Scenario: Deleting the main chat clears an open Changes view in both GUI processes
    Given a Changes selection fixture is open beside a drafted main conversation
    When I select fixture code with the real diff renderer
    And I ask about that selection and follow up
    Then deleting the main chat removes the discussion in both GUI processes
