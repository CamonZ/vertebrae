---------------------------- MODULE TurnDelivery ----------------------------
EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS
    Requests,
    MaxGen,
    AllowRetryAfterDispatch, RecoveryEnabled

VARIABLES
    gen,
    queuePaused,
    queue,
    active,
    ledger,
    dispatchCount,
    dispatchedOrder,
    acceptedOrder

vars == <<gen, queuePaused, queue, active, ledger, dispatchCount, dispatchedOrder, acceptedOrder>>

Init ==
    /\ gen = 1
    /\ queuePaused = FALSE
    /\ queue = <<>>
    /\ active = "none"
    /\ ledger = [r \in Requests |-> "unseen"]
    /\ dispatchCount = [r \in Requests |-> 0]
    /\ dispatchedOrder = <<>>
    /\ acceptedOrder = <<>>

HasUncertain ==
    \E r \in Requests : ledger[r] = "uncertain"

CanDrain ==
    /\ active = "none"
    /\ ~queuePaused
    /\ ~HasUncertain
    /\ Len(queue) > 0

Submit(r) ==
    /\ r \in Requests
    /\ IF ledger[r] /= "unseen"
       THEN \* Idempotent deduplication: no state change, never re-dispatched
            UNCHANGED vars
       ELSE IF active = "none" /\ ~queuePaused /\ ~HasUncertain /\ Len(queue) = 0
            THEN \* Enqueue and immediately dispatch head
                 /\ active' = r
                 /\ acceptedOrder' = Append(acceptedOrder, r)
                 /\ ledger' = [ledger EXCEPT ![r] = "dispatched"]
                 /\ dispatchCount' = [dispatchCount EXCEPT ![r] = @ + 1]
                 /\ dispatchedOrder' = Append(dispatchedOrder, r)
                 /\ UNCHANGED <<gen, queuePaused, queue>>
            ELSE \* Enqueue at tail in strict FIFO order
                 /\ acceptedOrder' = Append(acceptedOrder, r)
                 /\ ledger' = [ledger EXCEPT ![r] = "queued"]
                 /\ queue' = Append(queue, r)
                 /\ UNCHANGED <<gen, queuePaused, active, dispatchCount, dispatchedOrder>>

ProviderConfirm(r) ==
    /\ active = r
    /\ ledger[r] = "dispatched"
    /\ ledger' = [ledger EXCEPT ![r] = "confirmed"]
    /\ UNCHANGED <<acceptedOrder, gen, queuePaused, queue, active, dispatchCount, dispatchedOrder>>

TurnEndedSuccess(r) ==
    /\ active = r
    /\ ledger[r] \in {"dispatched", "confirmed"}
    /\ IF ~queuePaused /\ ~HasUncertain /\ Len(queue) > 0
       THEN LET nxt == Head(queue) IN
            /\ active' = nxt
            /\ queue' = Tail(queue)
            /\ ledger' = [ledger EXCEPT ![r] = "completed", ![nxt] = "dispatched"]
            /\ dispatchCount' = [dispatchCount EXCEPT ![nxt] = @ + 1]
            /\ dispatchedOrder' = Append(dispatchedOrder, nxt)
            /\ UNCHANGED <<acceptedOrder, gen, queuePaused>>
       ELSE /\ active' = "none"
            /\ ledger' = [ledger EXCEPT ![r] = "completed"]
            /\ UNCHANGED <<acceptedOrder, gen, queuePaused, queue, dispatchCount, dispatchedOrder>>

DuplicateTurnEnded(r) ==
    /\ r \in Requests
    /\ active /= r
    /\ UNCHANGED vars

ProviderCrash ==
    /\ gen < MaxGen
    /\ gen' = gen + 1
    /\ IF active /= "none" /\ ledger[active] = "dispatched"
       THEN IF AllowRetryAfterDispatch
            THEN \* Deliberately broken mode: auto-retry after dispatch
                 /\ dispatchCount' = [dispatchCount EXCEPT ![active] = @ + 1]
                 /\ UNCHANGED <<acceptedOrder, queuePaused, queue, active, ledger, dispatchedOrder>>
            ELSE /\ ledger' = [ledger EXCEPT ![active] = "uncertain"]
                 /\ active' = "none"
                 /\ queuePaused' = TRUE
                 /\ UNCHANGED <<acceptedOrder, queue, dispatchCount, dispatchedOrder>>
       ELSE IF active /= "none" /\ ledger[active] = "confirmed"
            THEN /\ ledger' = [ledger EXCEPT ![active] = "completed"]
                 /\ active' = "none"
                 /\ queuePaused' = (Len(queue) > 0)
                 /\ UNCHANGED <<acceptedOrder, queue, dispatchCount, dispatchedOrder>>
            ELSE UNCHANGED <<acceptedOrder, queuePaused, queue, active, ledger, dispatchCount, dispatchedOrder>>

ReconcileUncertain(r) ==
    /\ r \in Requests
    /\ ledger[r] = "uncertain"
    /\ ledger' = [ledger EXCEPT ![r] = "completed"]
    /\ UNCHANGED <<acceptedOrder, gen, queuePaused, queue, active, dispatchCount, dispatchedOrder>>

ResumeQueue ==
    /\ ~HasUncertain
    /\ queuePaused
    /\ IF active = "none" /\ ~HasUncertain /\ Len(queue) > 0
       THEN LET nxt == Head(queue) IN
            /\ queuePaused' = FALSE
            /\ active' = nxt
            /\ queue' = Tail(queue)
            /\ ledger' = [ledger EXCEPT ![nxt] = "dispatched"]
            /\ dispatchCount' = [dispatchCount EXCEPT ![nxt] = @ + 1]
            /\ dispatchedOrder' = Append(dispatchedOrder, nxt)
            /\ UNCHANGED <<acceptedOrder, gen>>
       ELSE /\ queuePaused' = FALSE
            /\ UNCHANGED <<acceptedOrder, gen, queue, active, ledger, dispatchCount, dispatchedOrder>>

Stopped(r) ==
    /\ active = r
    /\ active' = "none"
    /\ ledger' = [ledger EXCEPT ![r] = "completed"]
    /\ queuePaused' = (Len(queue) > 0)
    /\ UNCHANGED <<acceptedOrder, gen, queue, dispatchCount, dispatchedOrder>>

TurnEndedFailed(r) == Stopped(r)
TurnEndedInterrupted(r) == Stopped(r)

PauseQueue ==
    /\ ~queuePaused
    /\ queuePaused' = TRUE
    /\ UNCHANGED <<acceptedOrder, gen, queue, active, ledger, dispatchCount, dispatchedOrder>>

DiscardQueued(r) ==
    /\ ledger[r] = "queued"
    /\ queue' = SelectSeq(queue, LAMBDA x : x /= r)
    /\ ledger' = [ledger EXCEPT ![r] = "discarded"]
    /\ UNCHANGED <<acceptedOrder, gen, queuePaused, active, dispatchCount, dispatchedOrder>>

DiscardQueue ==
    /\ queuePaused /\ ~HasUncertain /\ active = "none"
    /\ queue' = <<>>
    /\ queuePaused' = FALSE
    /\ ledger' = [r \in Requests |-> IF ledger[r] = "queued" THEN "discarded" ELSE ledger[r]]
    /\ UNCHANGED <<acceptedOrder, gen, active, dispatchCount, dispatchedOrder>>

ReconcileUncertainConfirmed(r) ==
    /\ ledger[r] = "uncertain"
    /\ active = "none"
    /\ active' = r
    /\ ledger' = [ledger EXCEPT ![r] = "confirmed"]
    /\ UNCHANGED <<acceptedOrder, gen, queuePaused, queue, dispatchCount, dispatchedOrder>>

Finish == \E r \in Requests : TurnEndedSuccess(r) \/ TurnEndedFailed(r) \/ TurnEndedInterrupted(r)
Recovery ==
    /\ RecoveryEnabled
    /\ (DiscardQueue \/ ResumeQueue \/ (\E r \in Requests : ReconcileUncertain(r) \/ ReconcileUncertainConfirmed(r) \/ DiscardQueued(r)))

Next ==
    \/ \E r \in Requests : Submit(r)
    \/ \E r \in Requests : ProviderConfirm(r)
    \/ Finish
    \/ \E r \in Requests : DuplicateTurnEnded(r)
    \/ ProviderCrash
    \/ Recovery
    \/ PauseQueue

Spec == Init /\ [][Next]_vars /\ WF_vars(Finish)
Waiting == RecoveryEnabled /\ (queuePaused \/ HasUncertain)
Progress == \A r \in Requests : (ledger[r] = "queued") ~> (dispatchCount[r] > 0 \/ ledger[r] = "discarded" \/ Waiting)

\* Invariants
DispatchedAtMostOnce ==
    \A r \in Requests : dispatchCount[r] <= 1

FIFO ==
    SelectSeq(acceptedOrder, LAMBDA r : ledger[r] /= "discarded") = dispatchedOrder \o queue

NoSilentDrop ==
    \A r \in Requests :
        ledger[r] = "queued" => \E i \in 1..Len(queue) : queue[i] = r

ActiveConsistent ==
    active = "none" \/ ledger[active] \in {"dispatched", "confirmed"}

=============================================================================
