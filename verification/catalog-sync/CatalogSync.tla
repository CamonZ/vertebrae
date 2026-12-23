---- MODULE CatalogSync ----
EXTENDS Naturals

CONSTANTS
    Projects,
    MaxRev,
    AllowResurrection

VARIABLES
    chatProject,
    chatDeleted,
    chatEverDeleted,
    chatRev,
    threadProject,
    threadDeleted,
    threadRev,
    outboxPending

vars == <<
    chatProject, chatDeleted, chatEverDeleted, chatRev,
    threadProject, threadDeleted, threadRev, outboxPending
>>

Init ==
    /\ chatProject = "proj-a"
    /\ chatDeleted = FALSE
    /\ chatEverDeleted = FALSE
    /\ chatRev = 1
    /\ threadProject = "proj-a"
    /\ threadDeleted = FALSE
    /\ threadRev = 1
    /\ outboxPending = FALSE

RelocateChat(target) ==
    /\ target \in Projects
    /\ target /= chatProject
    /\ ~chatDeleted
    /\ chatRev < MaxRev
    /\ threadRev < MaxRev
    /\ chatProject' = target
    /\ chatRev' = chatRev + 1
    /\ threadProject' = IF ~threadDeleted THEN target ELSE threadProject
    /\ threadRev' = IF ~threadDeleted THEN threadRev + 1 ELSE threadRev
    /\ outboxPending' = TRUE
    /\ UNCHANGED <<chatDeleted, chatEverDeleted, threadDeleted>>

DeleteChatCascade ==
    /\ ~chatDeleted
    /\ chatRev < MaxRev
    /\ threadRev < MaxRev
    /\ chatDeleted' = TRUE
    /\ chatEverDeleted' = TRUE
    /\ chatRev' = chatRev + 1
    /\ threadDeleted' = TRUE
    /\ threadRev' = IF ~threadDeleted THEN threadRev + 1 ELSE threadRev
    /\ outboxPending' = TRUE
    /\ UNCHANGED <<chatProject, threadProject>>

RemoteCdcMerge ==
    /\ chatDeleted
    /\ chatDeleted' = IF AllowResurrection THEN FALSE ELSE TRUE
    /\ UNCHANGED <<chatProject, chatEverDeleted, chatRev, threadProject, threadDeleted, threadRev, outboxPending>>

DeliverOutbox ==
    /\ outboxPending
    /\ outboxPending' = FALSE
    /\ UNCHANGED <<chatProject, chatDeleted, chatEverDeleted, chatRev, threadProject, threadDeleted, threadRev>>

Idle ==
    /\ ~outboxPending
    /\ UNCHANGED vars

Next ==
    \/ \E p \in Projects: RelocateChat(p)
    \/ DeleteChatCascade
    \/ RemoteCdcMerge
    \/ DeliverOutbox
    \/ Idle

Spec == Init /\ [][Next]_vars

TombstoneMonotonic ==
    chatEverDeleted => chatDeleted

CascadingTombstone ==
    chatDeleted => threadDeleted

ProjectConsistency ==
    (~chatDeleted /\ ~threadDeleted) => (chatProject = threadProject)

====
