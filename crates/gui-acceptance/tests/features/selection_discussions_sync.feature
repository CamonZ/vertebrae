@selection_discussions
Feature: Synchronize review threads between GUI processes
  Scenario: Review threads stream across GUI processes and recover after cache loss
    When two GUI processes create, cascade-delete and recover review threads

  Scenario: Deleting the main chat clears an open Changes view in both GUI processes
    Given a Changes selection fixture is open beside a drafted main conversation
    When I select fixture code with the real diff renderer
    And I ask about that selection and follow up
    Then deleting the main chat removes the discussion in both GUI processes

  @multi_project
  Scenario: Reconnect delivers queued discussions in reference order and isolates rejections
    When an offline GUI queues discussions, including under a parent deleted by another GUI
