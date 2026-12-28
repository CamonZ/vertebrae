Feature: Review thread sync between two daemons
  Two daemons with separate homes and caches share one account, installation
  and pair of projects. The peer reaches Sacrum over a link that can be cut.
  Results are read from Sacrum directly as well as from each daemon.

  Scenario: Thread changes reach the peer and a lost cache recovers from Sacrum
    Given two daemons share two projects but not their caches
    When the first daemon saves review threads in both projects
    Then the peer receives every thread in its own project
    When the first daemon deletes one of the main chats
    Then only that chat's thread is deleted from both daemons and Sacrum
    When the peer restarts offline without its catalog cache
    Then the peer lists no review threads
    When the peer reconnects to Sacrum
    And a client asks the peer to recover its catalog
    Then the peer announces recovery and lists the surviving threads
    And the peer refuses to edit the deleted thread without writing to Sacrum

  Scenario: Reconnect delivers queued discussions in order and isolates rejections
    Given two daemons share two projects but not their caches
    And both daemons know a main chat
    When the peer goes offline right after a background sync
    And the peer queues a discussion in each project
    And the peer queues an invalid thread and a discussion under the known chat
    Then the peer holds all of them and Sacrum has none
    When the first daemon deletes the known chat
    And the peer reconnects to Sacrum
    Then the peer keeps only the invalid thread, marked as rejected
    And the peer drops the discussion whose main chat was deleted
    And each project's writes reached Sacrum in dependency order
    And Sacrum and the first daemon have exactly the valid discussions
    And the peer's chat index links each discussion to its main chat

  Scenario: A reply lost during reconnect delivery does not repeat the write
    Given two daemons share two projects but not their caches
    When the peer goes offline
    And the peer queues a discussion in each project
    And the peer reconnects but loses the reply to its first thread
    Then Sacrum has that thread while the peer still holds it and its discussion
    When the peer reconnects to Sacrum
    Then the peer has nothing left to deliver
    And Sacrum and the first daemon have exactly the valid discussions
    And Sacrum applied each queued write once
