Feature: Review discussions through the local API
  A review discussion is a side conversation anchored to selected code. The
  daemon saves its anchor, its link to the main conversation and its provider
  session, and starts its agent. These scenarios restart the daemon and read
  the saved records back from it and from Sacrum.

  Scenario: A discussion keeps its position and original snippet through edits and restarts
    Given a daemon for a project with a changed line
    When I open the project over the local API
    And I anchor a discussion on the changed line
    Then the discussion is saved at line 2
    When a line is inserted above the selection
    And the discussion's new position is saved
    And I restart the daemon
    And I open the project over the local API
    Then the discussion is saved at line 3
    When the selected line is edited
    And the discussion's new position is saved
    And the discussion is told that its code changed
    And I restart the daemon
    And I open the project over the local API
    Then the discussion is saved as outdated and already told

  Scenario: A discussion on an unchanged line of a full file keeps its range
    Given a daemon for a project with a changed line
    When I open the project over the local API
    And I anchor a discussion on an unchanged line of the full file
    Then the discussion is saved at line 1
    When the line below the selection is edited
    And the discussion's new position is saved
    And I restart the daemon
    And I open the project over the local API
    Then the discussion is saved at line 1

  Scenario: A discussion resumes its own conversation after a restart
    Given a daemon for a project with a changed line
    When I open the project over the local API
    And the main conversation answers a question
    And I anchor a discussion on the changed line
    And I ask the discussion a question and a follow-up
    Then both turns ran in one provider session of its own
    And Sacrum records the discussion under its parent and thread
    When I restart the daemon
    And I open the project over the local API
    Then both conversations keep their saved identities
    When I ask the discussion a question after the restart
    Then the question resumes the discussion's provider session
    And both conversations keep their saved identities

  Scenario: A tool-patch thread without a conversation accepts its first question after a restart
    Given a daemon for a project with a changed line
    When I open the project over the local API
    And the main conversation records a tool patch
    And I anchor a discussion on the recorded patch
    Then the thread is saved on its tool call without a conversation
    When I restart the daemon
    And I open the project over the local API
    Then the thread is saved on its tool call without a conversation
    When I ask the discussion its first question
    Then the question starts a new provider session
    And Sacrum records the discussion under its parent and thread

  Scenario: Discussions on recorded files belong to the turn that supplied the text
    Given a daemon for a project with a changed line
    When I open the project over the local API
    And two main turns record different versions of the file
    And I anchor a discussion on each recorded version
    Then another conversation cannot anchor on those turns
    When the live file is deleted
    And I restart the daemon
    And I open the project over the local API
    Then each discussion keeps its own turn and recorded text

  Scenario: A discussion reads files with the main tools but its own model
    Given a daemon for a project with a changed line
    When I open the project over the local API
    And the main conversation answers a question
    And I anchor a discussion on the changed line
    And the discussion reads the file on a model of its own
    Then the Read call and its result reach only the discussion
    And the discussion has the main conversation's tools and permissions
    And only the discussion uses its own model
    When the main conversation gets another question
    Then the main conversation continues on its original launch
    When I restart the daemon
    And I open the project over the local API
    Then both conversations keep their saved identities
