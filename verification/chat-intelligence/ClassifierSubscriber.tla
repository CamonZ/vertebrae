--------------------------- MODULE ClassifierSubscriber ---------------------------
EXTENDS Naturals

\* Formal model of crates/chat-intelligence/src/state_machine.rs::step.
\* Explicit state machine:
\*   Idle -> Debouncing -> Inferring(turn_seq, gen) -> Committed | Superseded | Cancelled
\*
\* Models races where slow background inference from turn N finishes:
\*   1. after turn N+1 arrives,
\*   2. after a manual user override (ticket/worktree selection), or
\*   3. after session close / tombstone.

CONSTANTS
    MaxTurnSeq,
    MaxGen,
    MaxInFlight,
    EnforceGuards

VARIABLES
    phase,
    closed,
    latestTurnSeq,
    gen,
    manualOverrideGen,
    pendingTurnSeq,
    activeTurnSeq,
    activeGen,
    inFlight,
    committedTurnSeq,
    committedSource,
    committedGen,
    writesAfterClose

vars == <<
    phase,
    closed,
    latestTurnSeq,
    gen,
    manualOverrideGen,
    pendingTurnSeq,
    activeTurnSeq,
    activeGen,
    inFlight,
    committedTurnSeq,
    committedSource,
    committedGen,
    writesAfterClose
>>

Phases == {
    "Idle",
    "Debouncing",
    "Inferring",
    "Committed",
    "Superseded",
    "Cancelled"
}

Sources == {"None", "Inferred", "Manual"}

Init ==
    /\ phase = "Idle"
    /\ closed = FALSE
    /\ latestTurnSeq = 0
    /\ gen = 0
    /\ manualOverrideGen = 0
    /\ pendingTurnSeq = 0
    /\ activeTurnSeq = 0
    /\ activeGen = 0
    /\ inFlight = 0
    /\ committedTurnSeq = 0
    /\ committedSource = "None"
    /\ committedGen = 0
    /\ writesAfterClose = 0

\* A new turn event arrives (turn N, N+1, ...).
TurnEvent ==
    /\ ~closed
    /\ latestTurnSeq < MaxTurnSeq
    /\ LET nextSeq == latestTurnSeq + 1 IN
       /\ latestTurnSeq' = nextSeq
       /\ pendingTurnSeq' = nextSeq
       /\ phase' = IF phase = "Inferring" THEN "Inferring" ELSE "Debouncing"
       /\ UNCHANGED <<closed, gen, manualOverrideGen, activeTurnSeq, activeGen,
                      inFlight, committedTurnSeq, committedSource, committedGen,
                      writesAfterClose>>

\* Debounce timer fires and launches background inference if under concurrency cap.
DebounceFired ==
    /\ ~closed
    /\ phase = "Debouncing"
    /\ pendingTurnSeq > 0
    /\ gen < MaxGen
    /\ IF EnforceGuards /\ inFlight >= MaxInFlight THEN
           UNCHANGED vars
       ELSE
           /\ gen' = gen + 1
           /\ activeTurnSeq' = pendingTurnSeq
           /\ activeGen' = gen + 1
           /\ pendingTurnSeq' = 0
           /\ inFlight' = inFlight + 1
           /\ phase' = "Inferring"
           /\ UNCHANGED <<closed, latestTurnSeq, manualOverrideGen,
                          committedTurnSeq, committedSource, committedGen,
                          writesAfterClose>>

\* User manually selects a ticket or worktree, superseding older in-flight inference.
ManualOverride ==
    /\ ~closed
    /\ gen < MaxGen
    /\ LET nextGen == gen + 1 IN
       /\ gen' = nextGen
       /\ manualOverrideGen' = nextGen
       /\ committedSource' = "Manual"
       /\ committedGen' = nextGen
       /\ committedTurnSeq' = latestTurnSeq
       /\ IF phase = "Inferring" THEN
              /\ UNCHANGED <<phase, pendingTurnSeq>>
          ELSE
              /\ pendingTurnSeq' = 0
              /\ phase' = "Committed"
       /\ UNCHANGED <<closed, latestTurnSeq, activeTurnSeq, activeGen,
                      inFlight, writesAfterClose>>

\* Slow or timely background inference completes.
InferenceFinished ==
    /\ inFlight > 0
    /\ activeTurnSeq > 0
    /\ activeGen > 0
    /\ inFlight' = inFlight - 1
    /\ activeTurnSeq' = 0
    /\ activeGen' = 0
    /\ IF closed THEN
           IF EnforceGuards THEN
               /\ phase' = "Cancelled"
               /\ UNCHANGED <<closed, latestTurnSeq, gen, manualOverrideGen,
                              pendingTurnSeq, committedTurnSeq, committedSource,
                              committedGen, writesAfterClose>>
           ELSE
               /\ phase' = "Committed"
               /\ committedTurnSeq' = activeTurnSeq
               /\ committedSource' = "Inferred"
               /\ committedGen' = activeGen
               /\ writesAfterClose' = writesAfterClose + 1
               /\ UNCHANGED <<closed, latestTurnSeq, gen, manualOverrideGen,
                              pendingTurnSeq>>
       ELSE IF EnforceGuards /\ (activeTurnSeq < latestTurnSeq
                                 \/ activeGen < manualOverrideGen
                                 \/ activeTurnSeq < committedTurnSeq) THEN
           /\ phase' = "Superseded"
           /\ UNCHANGED <<closed, latestTurnSeq, gen, manualOverrideGen,
                          pendingTurnSeq, committedTurnSeq, committedSource,
                          committedGen, writesAfterClose>>
       ELSE
           /\ phase' = "Committed"
           /\ committedTurnSeq' = activeTurnSeq
           /\ committedSource' = "Inferred"
           /\ committedGen' = activeGen
           /\ UNCHANGED <<closed, latestTurnSeq, gen, manualOverrideGen,
                          pendingTurnSeq, writesAfterClose>>

\* In-flight inference fails or times out.
InferenceFailed ==
    /\ inFlight > 0
    /\ activeTurnSeq > 0
    /\ activeGen > 0
    /\ inFlight' = inFlight - 1
    /\ activeTurnSeq' = 0
    /\ activeGen' = 0
    /\ phase' = IF closed THEN "Cancelled" ELSE "Idle"
    /\ UNCHANGED <<closed, latestTurnSeq, gen, manualOverrideGen,
                   pendingTurnSeq, committedTurnSeq, committedSource,
                   committedGen, writesAfterClose>>

\* After a stale worker is superseded, resume debouncing the pending newer turn.
ResumePendingDebounce ==
    /\ ~closed
    /\ phase = "Superseded"
    /\ pendingTurnSeq > 0
    /\ phase' = "Debouncing"
    /\ UNCHANGED <<closed, latestTurnSeq, gen, manualOverrideGen,
                   pendingTurnSeq, activeTurnSeq, activeGen, inFlight,
                   committedTurnSeq, committedSource, committedGen,
                   writesAfterClose>>

\* Conversation closes or is tombstoned.
SessionClosed ==
    /\ ~closed
    /\ closed' = TRUE
    /\ pendingTurnSeq' = 0
    /\ phase' = "Cancelled"
    /\ UNCHANGED <<latestTurnSeq, gen, manualOverrideGen, activeTurnSeq,
                   activeGen, inFlight, committedTurnSeq, committedSource,
                   committedGen, writesAfterClose>>

\* Terminal or bound-reached quiescence so TLC/everystate deadlock checking
\* stays active for all reachable non-terminal states.
Quiescent ==
    /\ (closed /\ inFlight = 0)
       \/ (latestTurnSeq = MaxTurnSeq /\ gen = MaxGen /\ inFlight = 0)
    /\ UNCHANGED vars

Next ==
    \/ TurnEvent
    \/ DebounceFired
    \/ ManualOverride
    \/ InferenceFinished
    \/ InferenceFailed
    \/ ResumePendingDebounce
    \/ SessionClosed
    \/ Quiescent

Spec == Init /\ [][Next]_vars

TypeInvariant ==
    /\ phase \in Phases
    /\ closed \in BOOLEAN
    /\ latestTurnSeq \in 0..MaxTurnSeq
    /\ gen \in 0..MaxGen
    /\ manualOverrideGen \in 0..MaxGen
    /\ pendingTurnSeq \in 0..MaxTurnSeq
    /\ activeTurnSeq \in 0..MaxTurnSeq
    /\ activeGen \in 0..MaxGen
    /\ inFlight \in 0..(MaxInFlight + 1)
    /\ committedTurnSeq \in 0..MaxTurnSeq
    /\ committedSource \in Sources
    /\ committedGen \in 0..MaxGen
    /\ writesAfterClose \in Nat

\* Safety 1: In-flight inference concurrency stays strictly bounded.
BoundedInFlight ==
    inFlight <= MaxInFlight

\* Safety 2: Stale inference from turn N never overwrites a manual user override
\* or a newer turn N+1 result.
NoStaleOverwrite ==
    /\ (committedSource = "Inferred") => (committedGen >= manualOverrideGen)
    /\ (committedSource = "Inferred" /\ phase = "Committed") => (committedTurnSeq = latestTurnSeq)
    /\ (manualOverrideGen > 0 /\ committedGen = manualOverrideGen) => (committedSource = "Manual")

\* Safety 3: Zero writes occur after session close / tombstone.
NoWriteAfterClose ==
    writesAfterClose = 0

=============================================================================
