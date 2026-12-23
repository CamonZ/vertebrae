---------------------------- MODULE TurnDelivery ----------------------------
EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS
    Requests,
    MaxGen,
    AllowRetryAfterDispatch

VARIABLES
    gen,
    queuePaused,
    queue,
    active,
    ledger,
    dispatchCount,
    dispatchedOrder

vars == <<gen, queuePaused, queue, active, ledger, dispatchCount, dispatchedOrder>>

Init ==
    /\ gen = 1
    /\ queuePaused = FALSE
    /\ queue = <<>>
    /\ active = "none"
    /\ ledger = [r \in Requests |-> "unseen"]
    /\ dispatchCount = [r \in Requests |-> 0]
    /\ dispatchedOrder = <<>>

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
                 /\ ledger' = [ledger EXCEPT ![r] = "dispatched"]
                 /\ dispatchCount' = [dispatchCount EXCEPT ![r] = @ + 1]
                 /\ dispatchedOrder' = Append(dispatchedOrder, r)
                 /\ UNCHANGED <<gen, queuePaused, queue>>
            ELSE \* Enqueue at tail in strict FIFO order
                 /\ ledger' = [ledger EXCEPT ![r] = "queued"]
                 /\ queue' = Append(queue, r)
                 /\ UNCHANGED <<gen, queuePaused, active, dispatchCount, dispatchedOrder>>

ProviderConfirm(r) ==
    /\ active = r
    /\ ledger[r] = "dispatched"
    /\ ledger' = [ledger EXCEPT ![r] = "confirmed"]
    /\ UNCHANGED <<gen, queuePaused, queue, active, dispatchCount, dispatchedOrder>>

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
            /\ UNCHANGED <<gen, queuePaused>>
       ELSE /\ active' = "none"
            /\ ledger' = [ledger EXCEPT ![r] = "completed"]
            /\ UNCHANGED <<gen, queuePaused, queue, dispatchCount, dispatchedOrder>>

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
                 /\ UNCHANGED <<queuePaused, queue, active, ledger, dispatchedOrder>>
            ELSE /\ ledger' = [ledger EXCEPT ![active] = "uncertain"]
                 /\ active' = "none"
                 /\ queuePaused' = TRUE
                 /\ UNCHANGED <<queue, dispatchCount, dispatchedOrder>>
       ELSE IF active /= "none" /\ ledger[active] = "confirmed"
            THEN /\ ledger' = [ledger EXCEPT ![active] = "completed"]
                 /\ active' = "none"
                 /\ queuePaused' = TRUE
                 /\ UNCHANGED <<queue, dispatchCount, dispatchedOrder>>
            ELSE UNCHANGED <<queuePaused, queue, active, ledger, dispatchCount, dispatchedOrder>>

ReconcileUncertain(r) ==
    /\ r \in Requests
    /\ ledger[r] = "uncertain"
    /\ ledger' = [ledger EXCEPT ![r] = "completed"]
    /\ UNCHANGED <<gen, queuePaused, queue, active, dispatchCount, dispatchedOrder>>

ResumeQueue ==
    /\ queuePaused
    /\ IF active = "none" /\ ~HasUncertain /\ Len(queue) > 0
       THEN LET nxt == Head(queue) IN
            /\ queuePaused' = FALSE
            /\ active' = nxt
            /\ queue' = Tail(queue)
            /\ ledger' = [ledger EXCEPT ![nxt] = "dispatched"]
            /\ dispatchCount' = [dispatchCount EXCEPT ![nxt] = @ + 1]
            /\ dispatchedOrder' = Append(dispatchedOrder, nxt)
            /\ UNCHANGED <<gen>>
       ELSE /\ queuePaused' = FALSE
            /\ UNCHANGED <<gen, queue, active, ledger, dispatchCount, dispatchedOrder>>

Next ==
    \/ \E r \in Requests : Submit(r)
    \/ \E r \in Requests : ProviderConfirm(r)
    \/ \E r \in Requests : TurnEndedSuccess(r)
    \/ \E r \in Requests : DuplicateTurnEnded(r)
    \/ ProviderCrash
    \/ \E r \in Requests : ReconcileUncertain(r)
    \/ ResumeQueue

Spec == Init /\ [][Next]_vars

\* Invariants
DispatchedAtMostOnce ==
    \A r \in Requests : dispatchCount[r] <= 1

NoSilentDrop ==
    \A r \in Requests :
        ledger[r] = "queued" => \E i \in 1..Len(queue) : queue[i] = r

ActiveConsistent ==
    active = "none" \/ ledger[active] \in {"dispatched", "confirmed"}

=============================================================================
