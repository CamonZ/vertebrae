---- MODULE GateSync ----
(* Overlapping reads of one run and the gate status its chat shows. *)
EXTENDS Naturals

CONSTANTS
    Stages,      \* the run's gate history is 1..Stages and only moves forward
    Reads,       \* reads are 1..Reads, in start order
    LatestWins   \* an answer older than the one already shown is dropped

VARIABLES
    run,      \* the run's current stage
    dirty,    \* a change has not started its read yet, or lost it to a failure
    started,  \* how many reads have started
    read,     \* "none", "sent", "answered" or "done" per read
    saw,      \* the stage each read returned
    newest,   \* the latest started read that has been shown
    shown     \* the stage the chat shows, 0 before the first answer

vars == <<run, dirty, started, read, saw, newest, shown>>
ReadIds == 1..Reads

Init ==
    /\ run = 1 /\ dirty = TRUE /\ started = 0
    /\ read = [r \in ReadIds |-> "none"]
    /\ saw = [r \in ReadIds |-> 0]
    /\ newest = 0 /\ shown = 0

(* The user is rejected and asked again, or the run stops: the last stage is closed. *)
Change ==
    /\ run < Stages
    /\ \E next \in (run + 1)..Stages : run' = next
    /\ dirty' = TRUE
    /\ UNCHANGED <<started, read, saw, newest, shown>>

Read ==
    /\ started < Reads
    /\ started' = started + 1
    /\ read' = [read EXCEPT ![started + 1] = "sent"]
    /\ dirty' = FALSE
    /\ UNCHANGED <<run, saw, newest, shown>>

Answer(r) ==
    /\ read[r] = "sent"
    /\ read' = [read EXCEPT ![r] = "answered"]
    /\ saw' = [saw EXCEPT ![r] = run]
    /\ UNCHANGED <<run, dirty, started, newest, shown>>

Show(r) ==
    /\ read[r] = "answered"
    /\ read' = [read EXCEPT ![r] = "done"]
    /\ IF r > newest \/ ~LatestWins
       THEN newest' = r /\ shown' = saw[r]
       ELSE UNCHANGED <<newest, shown>>
    /\ UNCHANGED <<run, dirty, started, saw>>

(* A failed read shows nothing. Only a later change or read repairs it. *)
Fail(r) ==
    /\ read[r] = "sent"
    /\ read' = [read EXCEPT ![r] = "done"]
    /\ dirty' = TRUE
    /\ UNCHANGED <<run, started, saw, newest, shown>>

Next ==
    \/ Change
    \/ Read
    \/ \E r \in ReadIds : Answer(r) \/ Show(r) \/ Fail(r)

Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ run \in 1..Stages /\ shown \in 0..Stages
    /\ started \in 0..Reads /\ newest \in 0..Reads
    /\ read \in [ReadIds -> {"none", "sent", "answered", "done"}]
    /\ saw \in [ReadIds -> 0..Stages]

(* Once the reads for every change have finished, the chat shows where the run is. *)
SettlesOnRun ==
    (~dirty /\ \A r \in ReadIds : read[r] \in {"none", "done"}) => shown = run
====
