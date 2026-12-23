------------------------ MODULE PermissionLifecycle ------------------------
EXTENDS Naturals, FiniteSets

(*
  TLA+ model of the reconnectable, generation-scoped permission and
  user-question registry in `crates/chat-runtime/src/permissions.rs`.

  Actions map 1:1 to Rust operations:
  - RequestPermission(r)   -> PermissionBridge::request_harness_control / register_pending_request
  - ClientDisconnect       -> Client drops event subscription before/during prompt
  - ClientReconnect        -> Client calls list_pending_permissions(conversation_id)
  - ClientApprove(r, g)    -> PermissionBridge::resolve_permission_decision(..., AllowOnce/AllowModified/AnswerQuestions)
  - ClientDeny(r, g)       -> PermissionBridge::resolve_permission_decision(..., Deny)
  - DuplicateReply(r)      -> Racing second client reply rejected (NotFound / AlreadyResolved)
  - TimeoutPermission(r)   -> Request timeout expires -> FailClosedCause::Timeout
  - InterruptTurn          -> InteractiveSession::interrupt -> FailClosedCause::Interrupted
  - ReplaceSession         -> PermissionBridge::advance_generation -> FailClosedCause::SessionReplaced
  - ProviderDisconnect     -> Session crash / socket EOF -> FailClosedCause::ProviderDisconnected
  - FailClosedPending(r)   -> Fail-closed sweep clearing pending prompts after interrupt/termination

  Check command:
    everystate verification/permission-lifecycle/PermissionLifecycle.tla
    everystate -config verification/permission-lifecycle/PermissionLifecycleBroken.cfg verification/permission-lifecycle/PermissionLifecycle.tla
    everystate conform -trace <trace.jsonl> verification/permission-lifecycle/PermissionLifecycle.tla
*)

CONSTANTS
    Requests,
    MaxGen,
    AllowBrokenBehavior

VARIABLES
    gen,
    clientConnected,
    sessionTerminated,
    turnInterrupted,
    status,
    requestGen,
    approvedGen,
    resolutionCount,
    explicitClientApproval

vars == <<
    gen,
    clientConnected,
    sessionTerminated,
    turnInterrupted,
    status,
    requestGen,
    approvedGen,
    resolutionCount,
    explicitClientApproval
>>

Statuses == {"unseen", "pending", "approved", "denied", "failed_closed"}

Init ==
    /\ gen = 1
    /\ clientConnected = TRUE
    /\ sessionTerminated = FALSE
    /\ turnInterrupted = FALSE
    /\ status = [r \in Requests |-> "unseen"]
    /\ requestGen = [r \in Requests |-> 0]
    /\ approvedGen = [r \in Requests |-> 0]
    /\ resolutionCount = [r \in Requests |-> 0]
    /\ explicitClientApproval = [r \in Requests |-> FALSE]

TypeOK ==
    /\ gen \in 1..MaxGen
    /\ clientConnected \in BOOLEAN
    /\ sessionTerminated \in BOOLEAN
    /\ turnInterrupted \in BOOLEAN
    /\ \A r \in Requests : status[r] \in Statuses
    /\ \A r \in Requests : requestGen[r] \in 0..MaxGen
    /\ \A r \in Requests : approvedGen[r] \in 0..MaxGen
    /\ \A r \in Requests : resolutionCount[r] \in 0..2
    /\ \A r \in Requests : explicitClientApproval[r] \in BOOLEAN

RequestPermission(r) ==
    /\ r \in Requests
    /\ ~sessionTerminated
    /\ ~turnInterrupted
    /\ status[r] = "unseen"
    /\ status' = [status EXCEPT ![r] = "pending"]
    /\ requestGen' = [requestGen EXCEPT ![r] = gen]
    /\ UNCHANGED <<gen, clientConnected, sessionTerminated, turnInterrupted,
                   approvedGen, resolutionCount, explicitClientApproval>>

ClientDisconnect ==
    /\ clientConnected
    /\ clientConnected' = FALSE
    /\ UNCHANGED <<gen, sessionTerminated, turnInterrupted, status,
                   requestGen, approvedGen, resolutionCount, explicitClientApproval>>

ClientReconnect ==
    /\ ~clientConnected
    /\ clientConnected' = TRUE
    /\ UNCHANGED <<gen, sessionTerminated, turnInterrupted, status,
                   requestGen, approvedGen, resolutionCount, explicitClientApproval>>

ClientApprove(r) ==
    /\ r \in Requests
    /\ clientConnected
    /\ status[r] = "pending"
    /\ IF AllowBrokenBehavior
       THEN \* Deliberately broken: allows cross-generation or post-termination approval
            /\ status' = [status EXCEPT ![r] = "approved"]
            /\ approvedGen' = [approvedGen EXCEPT ![r] = gen]
            /\ resolutionCount' = [resolutionCount EXCEPT ![r] = @ + 1]
            /\ explicitClientApproval' = [explicitClientApproval EXCEPT ![r] = TRUE]
            /\ UNCHANGED <<gen, clientConnected, sessionTerminated, turnInterrupted, requestGen>>
       ELSE /\ ~sessionTerminated
            /\ ~turnInterrupted
            /\ requestGen[r] = gen
            /\ status' = [status EXCEPT ![r] = "approved"]
            /\ approvedGen' = [approvedGen EXCEPT ![r] = gen]
            /\ resolutionCount' = [resolutionCount EXCEPT ![r] = @ + 1]
            /\ explicitClientApproval' = [explicitClientApproval EXCEPT ![r] = TRUE]
            /\ UNCHANGED <<gen, clientConnected, sessionTerminated, turnInterrupted, requestGen>>

ClientDeny(r) ==
    /\ r \in Requests
    /\ clientConnected
    /\ status[r] = "pending"
    /\ requestGen[r] = gen
    /\ status' = [status EXCEPT ![r] = "denied"]
    /\ resolutionCount' = [resolutionCount EXCEPT ![r] = @ + 1]
    /\ UNCHANGED <<gen, clientConnected, sessionTerminated, turnInterrupted,
                   requestGen, approvedGen, explicitClientApproval>>

DuplicateReply(r) ==
    /\ r \in Requests
    /\ status[r] \in {"approved", "denied", "failed_closed"}
    /\ IF AllowBrokenBehavior /\ resolutionCount[r] < 2
       THEN \* Deliberately broken: double resolution
            /\ resolutionCount' = [resolutionCount EXCEPT ![r] = @ + 1]
            /\ UNCHANGED <<gen, clientConnected, sessionTerminated, turnInterrupted,
                           status, requestGen, approvedGen, explicitClientApproval>>
       ELSE UNCHANGED vars

TimeoutPermission(r) ==
    /\ r \in Requests
    /\ status[r] = "pending"
    /\ status' = [status EXCEPT ![r] = "failed_closed"]
    /\ resolutionCount' = [resolutionCount EXCEPT ![r] = @ + 1]
    /\ UNCHANGED <<gen, clientConnected, sessionTerminated, turnInterrupted,
                   requestGen, approvedGen, explicitClientApproval>>

InterruptTurn ==
    /\ ~turnInterrupted
    /\ ~sessionTerminated
    /\ turnInterrupted' = TRUE
    /\ status' = [r \in Requests |->
                    IF status[r] = "pending" THEN "failed_closed" ELSE status[r]]
    /\ resolutionCount' = [r \in Requests |->
                    IF status[r] = "pending" THEN resolutionCount[r] + 1 ELSE resolutionCount[r]]
    /\ UNCHANGED <<gen, clientConnected, sessionTerminated,
                   requestGen, approvedGen, explicitClientApproval>>

ReplaceSession ==
    /\ gen < MaxGen
    /\ ~sessionTerminated
    /\ gen' = gen + 1
    /\ turnInterrupted' = FALSE
    /\ IF AllowBrokenBehavior
       THEN \* Deliberately broken: leaves old-generation prompts pending across replacement
            UNCHANGED <<clientConnected, sessionTerminated, status,
                        requestGen, approvedGen, resolutionCount, explicitClientApproval>>
       ELSE /\ status' = [r \in Requests |->
                            IF status[r] = "pending" THEN "failed_closed" ELSE status[r]]
            /\ resolutionCount' = [r \in Requests |->
                            IF status[r] = "pending" THEN resolutionCount[r] + 1 ELSE resolutionCount[r]]
            /\ UNCHANGED <<clientConnected, sessionTerminated,
                           requestGen, approvedGen, explicitClientApproval>>

ProviderDisconnect ==
    /\ ~sessionTerminated
    /\ sessionTerminated' = TRUE
    /\ status' = [r \in Requests |->
                    IF status[r] = "pending" THEN "failed_closed" ELSE status[r]]
    /\ resolutionCount' = [r \in Requests |->
                    IF status[r] = "pending" THEN resolutionCount[r] + 1 ELSE resolutionCount[r]]
    /\ UNCHANGED <<gen, clientConnected, turnInterrupted,
                   requestGen, approvedGen, explicitClientApproval>>

FailClosedPending(r) ==
    /\ r \in Requests
    /\ (sessionTerminated \/ turnInterrupted)
    /\ status[r] = "pending"
    /\ status' = [status EXCEPT ![r] = "failed_closed"]
    /\ resolutionCount' = [resolutionCount EXCEPT ![r] = @ + 1]
    /\ UNCHANGED <<gen, clientConnected, sessionTerminated, turnInterrupted,
                   requestGen, approvedGen, explicitClientApproval>>

Next ==
    \/ \E r \in Requests : RequestPermission(r)
    \/ ClientDisconnect
    \/ ClientReconnect
    \/ \E r \in Requests : ClientApprove(r)
    \/ \E r \in Requests : ClientDeny(r)
    \/ \E r \in Requests : DuplicateReply(r)
    \/ \E r \in Requests : TimeoutPermission(r)
    \/ InterruptTurn
    \/ ReplaceSession
    \/ ProviderDisconnect
    \/ \E r \in Requests : FailClosedPending(r)

Fairness ==
    \A r \in Requests : WF_vars(FailClosedPending(r))

Spec == Init /\ [][Next]_vars /\ Fairness

\* Safety Invariants
ResolvedAtMostOnce ==
    \A r \in Requests : resolutionCount[r] <= 1

NoImplicitApproval ==
    \A r \in Requests : status[r] = "approved" => explicitClientApproval[r]

NoCrossGenerationApproval ==
    \A r \in Requests : status[r] = "approved" => approvedGen[r] = requestGen[r]

\* Liveness Property: no stuck prompt after session termination or turn cancel
NoStuckPromptAfterTermination ==
    []((sessionTerminated \/ turnInterrupted) =>
        <>(\A r \in Requests : status[r] /= "pending"))

=============================================================================
