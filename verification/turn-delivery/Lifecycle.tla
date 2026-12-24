--------------------------- MODULE Lifecycle ---------------------------
EXTENDS Naturals
\* One conversation. owner 0 is down, 1 and 2 are distinct backends,
\* 3 means both have authority. Request 2 waits behind request 1.
\* Only terminal events use the modeled slot. full refers to the separate
\* command FIFO, which can stay full throughout a successful drain.
CONSTANT Fault
VARIABLES adopted, owner, phase, attempt, full, completed, sends, paused, reopened
vars == <<adopted, owner, phase, attempt, full, completed, sends, paused, reopened>>

Init == /\ adopted \in BOOLEAN /\ owner = 1 /\ phase = "ready"
        /\ attempt = 1 /\ completed = 0 /\ sends = 0
        /\ full = FALSE /\ paused = FALSE /\ reopened = FALSE

Dispatch == /\ phase = "ready" /\ phase' = "sent" /\ sends' = sends + 1
            /\ UNCHANGED <<adopted, owner, attempt, full, completed, paused, reopened>>
Saturate == /\ phase = "sent" /\ ~full /\ full' = TRUE
            /\ UNCHANGED <<adopted, owner, phase, attempt, completed, sends, paused, reopened>>
Emit == /\ phase = "sent" /\ phase' = "emitted"
        /\ UNCHANGED <<adopted, owner, attempt, full, completed, sends, paused, reopened>>
Route == /\ phase = "emitted" /\ phase' = IF adopted /\ Fault = 1 THEN "unrouted" ELSE "routed"
         /\ UNCHANGED <<adopted, owner, attempt, full, completed, sends, paused, reopened>>
Mailbox == /\ phase = "routed" /\ phase' = IF full /\ Fault = 2 THEN "lost" ELSE "pending"
           /\ UNCHANGED <<adopted, owner, attempt, full, completed, sends, paused, reopened>>
Process == /\ phase = "pending" /\ Fault # 6 /\ phase' = "processed"
           /\ UNCHANGED <<adopted, owner, attempt, full, completed, sends, paused, reopened>>
Commit == /\ phase = "processed" /\ completed' = attempt
          /\ phase' = IF attempt = 1 THEN "ready" ELSE "done"
          /\ attempt' = 2
          /\ UNCHANGED <<adopted, owner, full, sends, paused, reopened>>
Reopen == /\ owner = 1 /\ ~reopened /\ reopened' = TRUE
          /\ owner' = IF Fault = 3 THEN 3 ELSE owner
          /\ UNCHANGED <<adopted, phase, attempt, full, completed, sends, paused>>
Crash == /\ owner = 1 /\ phase' = "down" /\ owner' = 0
         /\ UNCHANGED <<adopted, attempt, full, completed, sends, paused, reopened>>
\* After Commit(1), the successor has durable dispatch intent even if its
\* transport write has not yet been observed.
Ambiguous == sends > 0 /\ completed < attempt
Recover == /\ owner = 0 /\ owner' = 2 /\ phase' = "recovered"
           /\ paused' = Ambiguous
           /\ completed' = IF Fault = 4 THEN 0 ELSE completed
           /\ UNCHANGED <<adopted, attempt, full, sends, reopened>>
Retry == /\ phase = "recovered" /\ paused /\ Fault = 5
         /\ sends' = sends + 1 /\ phase' = "retried"
         /\ UNCHANGED <<adopted, owner, attempt, full, completed, paused, reopened>>
Progress == Route \/ Mailbox \/ Process \/ Commit
Next == Dispatch \/ Saturate \/ Emit \/ Progress \/ Reopen \/ Crash \/ Recover \/ Retry
        \/ (phase \in {"done","recovered","retried","lost","unrouted"} /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)
EquivalentRouting == phase # "unrouted"
NoSilentLoss == phase # "lost"
ExclusiveOwner == owner # 3
NoLiveRecovery == (owner = 1 => ~paused /\ phase # "recovered")
CompletedStable == owner = 2 => completed >= attempt - 1 /\ (paused \/ completed = sends)
AtMostOnce == sends <= attempt /\ phase # "retried"
SafeRecovery == phase = "recovered" => (paused = Ambiguous)
Durable == \A i \in 1..2 : (attempt = i /\ phase = "emitted") ~> (completed >= i \/ owner # 1)
=============================================================================
