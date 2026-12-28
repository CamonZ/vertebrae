@selection_discussions
Feature: Ask and share from inline discussions
  Scenario: Passive selection preserves the main conversation and dirty documents
    Given a file is open beside a drafted main conversation
    When I exercise click drag shift-click and keyboard file selections
    Then selection alone opens no comment and sends no model request
    And the main draft and conversation scroll are preserved
    When I edit the selected file and try to close Files
    Then unsaved document protection keeps Files open

  Scenario: Ask and follow up in an anchored discussion
    Given a file is open beside a drafted main conversation
    When I select code in the open file
    And I ask about that selection and follow up
    Then the discussion is one session whose follow-up carries only the question
    When I close and reopen the discussion through its marker
    Then the anchored discussion and main draft are preserved

  Scenario: Inline discussion reads the file with the main chat's tools
    Given a file is open beside a drafted main conversation
    And the inline discussion agent reads the selected file with the Read tool
    When I select code in the open file
    And I ask the discussion to explain the selected file
    Then the Read tool call renders in the inline thread like the main chat
    And the discussion launch has the main chat's permissions

  Scenario: Attach code and explicitly send it to the main conversation
    Given an unborn Git checkout is open with a recorded tool patch
    When I select code in the recorded tool patch
    And I attach the selection to the main composer
    Then attachment alone sends no model request
    When I explicitly send the main draft
    Then the main request contains the selected code and question

  Scenario: Dedicated inline model survives reload and leaves the main conversation unchanged
    Given inline discussions use a dedicated model selected in Settings
    And a file is open beside a drafted main conversation
    When I select code in the open file
    And I ask about that selection and follow up
    Then the discussion is one session whose follow-up carries only the question
    And inline requests use the dedicated model without routine labels
    When I explicitly send the main draft
    Then the main conversation still uses its original model

  # Must follow the dedicated-model scenario, which saves a UI preference.
  Scenario: A later scenario starts with the default inline discussion model
    Then inline discussions follow the main chat model

  Scenario: Inline discussion layout and pending feedback follow both themes
    Given a file is open beside a drafted main conversation
    When I select code in the open file
    Then inline discussion rows and pending feedback render correctly across themes and widths
