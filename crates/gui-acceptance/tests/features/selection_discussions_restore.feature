@selection_discussions
Feature: Restore captured discussions and associate them with turns
  Scenario: A captured discussion stays hidden and resumes after restarting the GUI
    Given a Changes selection fixture is open beside a drafted main conversation
    When I select fixture code with the real diff renderer
    And I ask about that selection and follow up
    Then the captured discussion has a resumable catalog entry
    When I close and reopen the Changes view
    Then the anchored discussion and main draft are preserved
    When I restart the GUI application
    Then the discussion stays out of chat history and resumes from its diff marker

  Scenario: A captured tool-patch thread with no discussion accepts its first question after restart
    Given an unborn Git checkout is open with a recorded tool patch
    Then Changes and tool patches offer inline Ask only after the first commit
    When I save a tool-patch anchor without starting a discussion
    And I restart the GUI application
    Then I can start the restored discussion on the recorded tool patch

  Scenario: A recorded file discussion belongs to the turn that supplied the text
    Given two turns link to different recorded versions of the same file
    When I discuss the first recorded version
    Then the recorded discussion reopens on its own turn after the live file is deleted
