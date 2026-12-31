Feature: Human input gates through the local API
  A run waiting at a human_input step is answered through the requests the
  desktop app sends to the daemon: read, set and submit the gate's draft, open
  a chat bound to the gate, rebind that chat to a later attempt, and stop the
  run. Every scenario checks the outcome in Sacrum without the daemon, and in
  what the mock provider received.

  Background:
    Given a daemon that can host gate chats

  Scenario: A gate is answered through its draft without a chat
    Given a run waiting at a draftable gate
    When I record the gate answers '{"approved": true}'
    Then the draft still needs "reason"
    And the recorded answers '{"approved": true}' are announced to subscribers
    And submitting the draft is rejected for its missing "reason"
    And recording the gate answers '{"reason": 7}' is rejected for "reason"
    And recording the gate answers '{"nope": 1}' is rejected for "nope"
    And Sacrum still waits at the gate with the answers '{"approved": true}'
    When I record the gate answers '{"reason": "Ready to ship."}'
    Then the draft is complete
    When I submit the gate's draft
    Then the run completes with the gate answered '{"approved": true, "reason": "Ready to ship."}'
    And the gate no longer accepts answers
    And no provider conversation was started

  Scenario: The next step is asked with the gate's answer
    Given a run waiting at a gate whose answer the next step reads
    Then recording the gate answers '{"summary": ""}' is rejected for "summary"
    When I record the gate answers '{"summary": "Keep the checks open. Do not mark them passed."}'
    And the gate's draft is submitted twice at once
    Then the run completes with the gate answered '{"summary": "Keep the checks open. Do not mark them passed."}'
    And the gate no longer accepts answers
    And the next step was asked once, with the recorded summary

  Scenario: The next step is asked with every line of the gate's answer
    Given a run waiting at a gate whose answer the next step reads
    When I record the gate answers '{"summary": "Accepted.\n\nStill open:\n- credential rotation"}'
    And I submit the gate's draft
    Then the run completes with the gate answered '{"summary": "Accepted.\n\nStill open:\n- credential rotation"}'
    And the next step was asked once, with the recorded summary

  Scenario Outline: A gate chat gets the waiting gate's protocol and resumes its own conversation
    Given a run waiting at a whole-artifact gate
    Then the gate reports no draft
    When I open a "<harness>" gate chat with outdated gate details
    Then the provider started 1 conversation with the artifact protocol of the waiting gate
    And the provider received only the opening turn
    When I end the gate chat's session
    Then the ended session accepts no message
    When I resume the gate chat with "Where were we?"
    Then the provider continued the same conversation with "Where were we?"

    Examples:
      | harness |
      | claude  |
      | codex   |

  Scenario Outline: Answers outlive an ended chat and seed its replacement
    Given a run waiting at a draftable gate
    When I open a "<harness>" gate chat with outdated gate details
    Then the provider started 1 conversation with the draft protocol of the waiting gate
    When I record the gate answers '{"approved": true}'
    And I end the gate chat's session
    Then the ended session accepts no message
    And Sacrum still waits at the gate with the answers '{"approved": true}'
    When I open a "<harness>" gate chat with outdated gate details
    Then the provider started 2 conversations with the draft protocol of the waiting gate
    And the latest conversation starts from the answer "approved: true" with "reason" still needed
    When I record the gate answers '{"reason": "Ready to ship."}'
    And I submit the gate's draft
    Then the run completes with the gate answered '{"approved": true, "reason": "Ready to ship."}'

    Examples:
      | harness |
      | claude  |
      | codex   |

  Scenario Outline: A rejected draft returns to the same conversation with its answers
    Given a run waiting at a reviewed draftable gate
    When I open a "<harness>" gate chat with outdated gate details
    And I record the gate answers '{"approved": false, "reason": "The rollback plan is missing."}'
    And I submit the gate's draft
    Then the run returns to the gate for attempt 2
    And Sacrum still waits at the gate with the answers '{"approved": false, "reason": "The rollback plan is missing."}'
    And the earlier attempt accepts no answers, submission or chat
    When I rebind the gate chat to the waiting attempt
    Then the same conversation received 1 evaluation of attempt 2 with the reason "The rollback plan is missing."
    And the evaluation presents 'reason: "The rollback plan is missing."' as a previous answer
    And rebinding the gate chat again sends nothing
    When I record the gate answers '{"approved": true, "reason": "The rollback plan is attached."}'
    And I submit the gate's draft
    Then the run completes with the gate answered '{"approved": true, "reason": "The rollback plan is attached."}'
    And the gate accepts no chat
    And the same conversation received 1 evaluation of attempt 2 with the reason "The rollback plan is missing."

    Examples:
      | harness |
      | claude  |
      | codex   |

  Scenario: A rejected artifact returns to the same conversation with the new submit command
    Given a run waiting at a reviewed whole-artifact gate
    When I open a "claude" gate chat with outdated gate details
    And I attach the gate's artifact '{"approved": false, "reason": "The rollback plan is missing."}'
    Then the run returns to the gate for attempt 2
    When I rebind the gate chat to the waiting attempt
    Then the same conversation received 1 evaluation of attempt 2 with the reason "The rollback plan is missing."
    And rebinding the gate chat again sends nothing
    When I attach the gate's artifact '{"approved": true, "reason": "The rollback plan is attached."}'
    Then the run completes with the gate answered '{"approved": true, "reason": "The rollback plan is attached."}'
    And the gate accepts no chat
    And the same conversation received 1 evaluation of attempt 2 with the reason "The rollback plan is missing."

  Scenario: Stopping the run closes the gate and keeps its answers
    Given a run waiting at a draftable gate
    When I open a "claude" gate chat with outdated gate details
    And I record the gate answers '{"approved": true}'
    And I stop the gate's run
    Then the run is stopped at the gate with the answers '{"approved": true}'
    And the gate no longer accepts answers
    And the gate accepts no chat
    And the provider received only the opening turn
