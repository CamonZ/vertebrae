---- MODULE StreamFinal ----
(* Streamed assistant items, their final snapshots, and reopening from storage. *)
EXTENDS Naturals

CONSTANTS
    Items,
    Deltas,        \* chunks per item before its final snapshot
    KeepFirstFinal \* an item that has its final text ignores later events

VARIABLES
    sent,     \* chunks sent per item; Deltas + 1 once the final text is stored
    copies,   \* messages shown per item
    chunks,   \* chunks in a message that is still streaming
    final,    \* whether the message shows the final text
    replay,   \* "loading", "answered", "failed" or "loaded"
    page      \* the items in the answered replay

vars == <<sent, copies, chunks, final, replay, page>>
Sent == Deltas + 1
Stored == {i \in Items : sent[i] = Sent}

Init ==
    /\ sent = [i \in Items |-> 0]
    /\ copies = [i \in Items |-> 0]
    /\ chunks = [i \in Items |-> 0]
    /\ final = [i \in Items |-> FALSE]
    /\ replay = "loaded" /\ page = {}

ShowDelta(i) ==
    IF final[i]
    THEN /\ copies' = IF KeepFirstFinal THEN copies ELSE [copies EXCEPT ![i] = 2]
         /\ UNCHANGED <<chunks, final>>
    ELSE /\ copies' = [copies EXCEPT ![i] = 1]
         /\ chunks' = [chunks EXCEPT ![i] = @ + 1]
         /\ UNCHANGED final

ShowFinal(i) ==
    /\ copies' = [copies EXCEPT ![i] = IF final[i] /\ ~KeepFirstFinal THEN 2 ELSE 1]
    /\ chunks' = [chunks EXCEPT ![i] = 0]
    /\ final' = [final EXCEPT ![i] = TRUE]

Delta(i) ==
    /\ sent[i] < Deltas
    /\ sent' = [sent EXCEPT ![i] = @ + 1]
    /\ ShowDelta(i)
    /\ UNCHANGED <<replay, page>>

Finish(i) ==
    /\ sent[i] \in 1..Deltas
    /\ sent' = [sent EXCEPT ![i] = Sent]
    /\ ShowFinal(i)
    /\ UNCHANGED <<replay, page>>

LateDelta(i) ==
    /\ sent[i] = Sent
    /\ final[i] \/ chunks[i] < Deltas
    /\ ShowDelta(i)
    /\ UNCHANGED <<sent, replay, page>>

LateFinal(i) ==
    /\ sent[i] = Sent
    /\ ShowFinal(i)
    /\ UNCHANGED <<sent, replay, page>>

(* Closing a chat drops its messages. Opening it again reads them from storage. *)
Reopen ==
    /\ replay \in {"loaded", "failed"}
    /\ copies' = [i \in Items |-> 0]
    /\ chunks' = [i \in Items |-> 0]
    /\ final' = [i \in Items |-> FALSE]
    /\ replay' = "loading" /\ page' = {}
    /\ UNCHANGED sent

Answer ==
    /\ replay = "loading"
    /\ replay' = "answered" /\ page' = Stored
    /\ UNCHANGED <<sent, copies, chunks, final>>

Fail ==
    /\ replay = "loading"
    /\ replay' = "failed"
    /\ UNCHANGED <<sent, copies, chunks, final, page>>

Retry ==
    /\ replay = "failed"
    /\ replay' = "loading"
    /\ UNCHANGED <<sent, copies, chunks, final, page>>

Install ==
    /\ replay = "answered"
    /\ replay' = "loaded" /\ page' = {}
    /\ copies' = [i \in Items |-> IF i \in page THEN 1 ELSE copies[i]]
    /\ chunks' = [i \in Items |-> IF i \in page THEN 0 ELSE chunks[i]]
    /\ final' = [i \in Items |-> i \in page \/ final[i]]
    /\ UNCHANGED sent

Next ==
    \/ \E i \in Items : Delta(i) \/ Finish(i) \/ LateDelta(i) \/ LateFinal(i)
    \/ Reopen \/ Answer \/ Fail \/ Retry \/ Install

Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ sent \in [Items -> 0..Sent]
    /\ copies \in [Items -> 0..2]
    /\ chunks \in [Items -> 0..Deltas]
    /\ final \in [Items -> BOOLEAN]
    /\ replay \in {"loading", "answered", "failed", "loaded"}
    /\ page \subseteq Items

OneMessagePerItem == \A i \in Items : copies[i] <= 1

(* Once history has loaded, every finished item shows its final text exactly once. *)
OneFinalText ==
    replay = "loaded" => \A i \in Stored : copies[i] = 1 /\ final[i]
====
