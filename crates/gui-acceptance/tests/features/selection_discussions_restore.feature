@selection_discussions
Feature: Restore captured discussions and associate them with turns
  Scenario: A captured discussion stays hidden and resumes after restarting the GUI
    Given a file is open beside a drafted main conversation
    When I select code in the open file
    And I ask about that selection and follow up
    Then the captured discussion has a resumable catalog entry
    When I close and reopen the file with its section
    Then the anchored discussion and main draft are preserved
    When I restart the GUI application
    Then the discussion stays out of chat history and resumes from its marker

  Scenario: A recorded file discussion belongs to the turn that supplied the text
    Given two turns link to different recorded versions of the same file
    When I discuss the first recorded version
    Then the recorded discussion reopens on its own turn after the live file is deleted
