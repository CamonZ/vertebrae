@selection_discussions
Feature: Restore captured discussions and open linked files
  Scenario: A captured discussion stays hidden and resumes after restarting the GUI
    Given a file is open beside a drafted main conversation
    When I select code in the open file
    And I ask about that selection and follow up
    Then the captured discussion has a resumable catalog entry
    When I close and reopen the file with its section
    Then the anchored discussion and main draft are preserved
    When I restart the GUI application
    Then the discussion stays out of chat history and resumes from its marker

  Scenario: Links in old replies open the current file and its discussions
    Given two replies link to a file that changed after the first
    When I open the file from the first reply and discuss the linked line
    Then the discussion is about the current text and reopens from the second reply
