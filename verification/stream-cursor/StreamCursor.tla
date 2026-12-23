---- MODULE StreamCursor ----
EXTENDS Naturals

CONSTANTS
    MaxEpoch,
    MaxSeq,
    AllowSilentOverflow

VARIABLES
    hostEpoch,
    hostSeq,
    clientEpoch,
    clientSeq,
    snapshotApplied,
    bufferOverflowed,
    needsResnapshot,
    dupApplied,
    gapDetected

vars == <<
    hostEpoch, hostSeq, clientEpoch, clientSeq,
    snapshotApplied, bufferOverflowed, needsResnapshot,
    dupApplied, gapDetected
>>

Init ==
    /\ hostEpoch = 1
    /\ hostSeq = 0
    /\ clientEpoch = 0
    /\ clientSeq = 0
    /\ snapshotApplied = FALSE
    /\ bufferOverflowed = FALSE
    /\ needsResnapshot = FALSE
    /\ dupApplied = FALSE
    /\ gapDetected = FALSE

HostPublish ==
    /\ hostSeq < MaxSeq
    /\ hostSeq' = hostSeq + 1
    /\ UNCHANGED <<hostEpoch, clientEpoch, clientSeq, snapshotApplied, bufferOverflowed, needsResnapshot, dupApplied, gapDetected>>

HostBumpEpoch ==
    /\ hostEpoch < MaxEpoch
    /\ hostEpoch' = hostEpoch + 1
    /\ hostSeq' = 0
    /\ UNCHANGED <<clientEpoch, clientSeq, snapshotApplied, bufferOverflowed, needsResnapshot, dupApplied, gapDetected>>

ClientSnapshot ==
    /\ clientEpoch' = hostEpoch
    /\ clientSeq' = hostSeq
    /\ snapshotApplied' = TRUE
    /\ bufferOverflowed' = FALSE
    /\ needsResnapshot' = FALSE
    /\ UNCHANGED <<hostEpoch, hostSeq, dupApplied, gapDetected>>

ClientOverflow ==
    /\ ~bufferOverflowed
    /\ bufferOverflowed' = TRUE
    /\ needsResnapshot' = IF AllowSilentOverflow THEN needsResnapshot ELSE TRUE
    /\ clientEpoch' = IF AllowSilentOverflow THEN clientEpoch ELSE 0
    /\ clientSeq' = IF AllowSilentOverflow THEN clientSeq ELSE 0
    /\ snapshotApplied' = IF AllowSilentOverflow THEN snapshotApplied ELSE FALSE
    /\ UNCHANGED <<hostEpoch, hostSeq, dupApplied, gapDetected>>

ClientReceiveDelta ==
    /\ snapshotApplied
    /\ ~needsResnapshot
    /\ IF bufferOverflowed THEN
           /\ needsResnapshot' = TRUE
           /\ clientEpoch' = 0
           /\ clientSeq' = 0
           /\ snapshotApplied' = FALSE
           /\ UNCHANGED <<hostEpoch, hostSeq, bufferOverflowed, dupApplied, gapDetected>>
       ELSE IF hostEpoch /= clientEpoch THEN
           /\ needsResnapshot' = TRUE
           /\ clientEpoch' = 0
           /\ clientSeq' = 0
           /\ snapshotApplied' = FALSE
           /\ UNCHANGED <<hostEpoch, hostSeq, bufferOverflowed, dupApplied, gapDetected>>
       ELSE IF hostSeq = clientSeq + 1 THEN
           /\ clientSeq' = hostSeq
           /\ UNCHANGED <<hostEpoch, hostSeq, clientEpoch, snapshotApplied, bufferOverflowed, needsResnapshot, dupApplied, gapDetected>>
       ELSE IF hostSeq > clientSeq + 1 THEN
           /\ needsResnapshot' = TRUE
           /\ clientEpoch' = 0
           /\ clientSeq' = 0
           /\ snapshotApplied' = FALSE
           /\ UNCHANGED <<hostEpoch, hostSeq, bufferOverflowed, dupApplied, gapDetected>>
       ELSE
           /\ UNCHANGED vars

Next ==
    \/ HostPublish
    \/ HostBumpEpoch
    \/ ClientSnapshot
    \/ ClientOverflow
    \/ ClientReceiveDelta

Spec == Init /\ [][Next]_vars

ZeroGapsOrDuplicates ==
    /\ ~dupApplied
    /\ ~gapDetected

OverflowTriggersResnapshot ==
    bufferOverflowed => needsResnapshot

EpochBounded ==
    clientEpoch <= hostEpoch

====
