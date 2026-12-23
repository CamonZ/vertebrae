--------------------------- MODULE HostOwnership ---------------------------
\* Formal model of vtb-daemon dual-peer ownership and retirement invariants.
\*
\* Maps 1-to-1 to:
\*   - crates/daemon/src/host_lock.rs (DaemonHostLock)
\*   - crates/daemon/src/host.rs      (DaemonHost, LocalHost, WorkflowHostState, workflow_host_step)
\*
\* Run with:
\*   everystate -config HostOwnership.cfg HostOwnership.tla

EXTENDS FiniteSets, Naturals

CONSTANTS
    Daemons,                  \* Set of candidate daemon instances, e.g. {"d1", "d2"}
    LockGuard,                \* TRUE in production: acquire exclusive data_dir lock before booting LocalHost
    RetireKillsLocalHost,     \* FALSE in production: retiring WorkflowHost never stops LocalHost
    AllowWorkflowAfterRetire  \* FALSE in production: Retired prevents any workflow execution

VARIABLES
    lockHolder,       \* "none" or a daemon d \in Daemons holding vtb-daemon.lock
    localHostState,   \* [d \in Daemons |-> "Stopped" | "Running"]
    activeChats,      \* [d \in Daemons |-> BOOLEAN]
    workflowState,    \* [d \in Daemons |-> "Unenrolled" | "Connecting" | "Connected" | "AwaitingReenrollment" | "Retired"]
    workflowRunning,  \* [d \in Daemons |-> BOOLEAN]
    retiredWithChat   \* BOOLEAN: ghost latch recording whether a retirement occurred while a chat was active and LocalHost stayed up

vars == <<lockHolder, localHostState, activeChats, workflowState, workflowRunning, retiredWithChat>>

WorkflowStates == {"Unenrolled", "Connecting", "Connected", "AwaitingReenrollment", "Retired"}

TypeOK ==
    /\ lockHolder \in Daemons \cup {"none"}
    /\ localHostState \in [Daemons -> {"Stopped", "Running"}]
    /\ activeChats \in [Daemons -> BOOLEAN]
    /\ workflowState \in [Daemons -> WorkflowStates]
    /\ workflowRunning \in [Daemons -> BOOLEAN]
    /\ retiredWithChat \in BOOLEAN

Init ==
    /\ lockHolder = "none"
    /\ localHostState = [d \in Daemons |-> "Stopped"]
    /\ activeChats = [d \in Daemons |-> FALSE]
    /\ workflowState = [d \in Daemons |-> "Unenrolled"]
    /\ workflowRunning = [d \in Daemons |-> FALSE]
    /\ retiredWithChat = FALSE

\* DaemonHost::boot_in — acquire exclusive lock and boot LocalHost unconditionally.
BootLocalHost(d) ==
    /\ localHostState[d] = "Stopped"
    /\ (LockGuard => lockHolder = "none")
    /\ lockHolder' = d
    /\ localHostState' = [localHostState EXCEPT ![d] = "Running"]
    /\ workflowState' = [workflowState EXCEPT ![d] = "Unenrolled"]
    /\ workflowRunning' = [workflowRunning EXCEPT ![d] = FALSE]
    /\ UNCHANGED <<activeChats, retiredWithChat>>

\* LocalHost::client — start an interactive chat session while LocalHost is running.
StartChat(d) ==
    /\ localHostState[d] = "Running"
    /\ ~activeChats[d]
    /\ activeChats' = [activeChats EXCEPT ![d] = TRUE]
    /\ UNCHANGED <<lockHolder, localHostState, workflowState, workflowRunning, retiredWithChat>>

\* LocalHost::client — close an interactive chat session.
EndChat(d) ==
    /\ activeChats[d]
    /\ activeChats' = [activeChats EXCEPT ![d] = FALSE]
    /\ UNCHANGED <<lockHolder, localHostState, workflowState, workflowRunning, retiredWithChat>>

\* workflow_host_step(_, EnrollmentLoaded) — load enrollment from daemon.toml.
LoadEnrollment(d) ==
    /\ localHostState[d] = "Running"
    /\ workflowState[d] = "Unenrolled"
    /\ workflowState' = [workflowState EXCEPT ![d] = "Connecting"]
    /\ UNCHANGED <<lockHolder, localHostState, activeChats, workflowRunning, retiredWithChat>>

\* workflow_host_step(Connecting, Connected) — establish Sacrum connection.
ConnectWorkflow(d) ==
    /\ localHostState[d] = "Running"
    /\ workflowState[d] = "Connecting"
    /\ workflowState' = [workflowState EXCEPT ![d] = "Connected"]
    /\ UNCHANGED <<lockHolder, localHostState, activeChats, workflowRunning, retiredWithChat>>

\* Execute a workflow step when Connected (or erroneously when Retired if broken).
RunWorkflowStep(d) ==
    /\ localHostState[d] = "Running"
    /\ (workflowState[d] = "Connected" \/ (AllowWorkflowAfterRetire /\ workflowState[d] = "Retired"))
    /\ workflowRunning' = [workflowRunning EXCEPT ![d] = TRUE]
    /\ UNCHANGED <<lockHolder, localHostState, activeChats, workflowState, retiredWithChat>>

FinishWorkflowStep(d) ==
    /\ workflowRunning[d]
    /\ workflowRunning' = [workflowRunning EXCEPT ![d] = FALSE]
    /\ UNCHANGED <<lockHolder, localHostState, activeChats, workflowState, retiredWithChat>>

\* workflow_host_step(_, NeedsReenrollment { reason != IdentityRetired })
RequireReenrollment(d) ==
    /\ workflowState[d] \in {"Connecting", "Connected"}
    /\ workflowState' = [workflowState EXCEPT ![d] = "AwaitingReenrollment"]
    /\ workflowRunning' = [workflowRunning EXCEPT ![d] = FALSE]
    /\ UNCHANGED <<lockHolder, localHostState, activeChats, retiredWithChat>>

\* workflow_host_step(AwaitingReenrollment, Reenrolled)
Reenroll(d) ==
    /\ localHostState[d] = "Running"
    /\ workflowState[d] = "AwaitingReenrollment"
    /\ workflowState' = [workflowState EXCEPT ![d] = "Connecting"]
    /\ UNCHANGED <<lockHolder, localHostState, activeChats, workflowRunning, retiredWithChat>>

\* workflow_host_step(_, NeedsReenrollment { IdentityRetired } | IdentityRetired)
\* Stops ONLY WorkflowHost; LocalHost and active chats survive intact.
RetireWorkflow(d) ==
    /\ localHostState[d] = "Running"
    /\ workflowState[d] \in {"Connecting", "Connected", "AwaitingReenrollment"}
    /\ workflowState' = [workflowState EXCEPT ![d] = "Retired"]
    /\ workflowRunning' = [workflowRunning EXCEPT ![d] = FALSE]
    /\ IF RetireKillsLocalHost
       THEN /\ localHostState' = [localHostState EXCEPT ![d] = "Stopped"]
            /\ activeChats' = [activeChats EXCEPT ![d] = FALSE]
            /\ lockHolder' = IF lockHolder = d THEN "none" ELSE lockHolder
            /\ retiredWithChat' = (retiredWithChat \/ activeChats[d])
       ELSE /\ UNCHANGED <<lockHolder, localHostState, activeChats, retiredWithChat>>

\* DaemonHost::shutdown — stop both peers, close chats, and release lock.
ShutdownDaemon(d) ==
    /\ localHostState[d] = "Running"
    /\ localHostState' = [localHostState EXCEPT ![d] = "Stopped"]
    /\ activeChats' = [activeChats EXCEPT ![d] = FALSE]
    /\ workflowState' = [workflowState EXCEPT ![d] = "Unenrolled"]
    /\ workflowRunning' = [workflowRunning EXCEPT ![d] = FALSE]
    /\ lockHolder' = IF lockHolder = d THEN "none" ELSE lockHolder
    /\ UNCHANGED retiredWithChat

Next ==
    \E d \in Daemons :
        \/ BootLocalHost(d)
        \/ StartChat(d)
        \/ EndChat(d)
        \/ LoadEnrollment(d)
        \/ ConnectWorkflow(d)
        \/ RunWorkflowStep(d)
        \/ FinishWorkflowStep(d)
        \/ RequireReenrollment(d)
        \/ Reenroll(d)
        \/ RetireWorkflow(d)
        \/ ShutdownDaemon(d)

Spec == Init /\ [][Next]_vars

\* --- Safety Invariants ---

\* At most one daemon instance can run LocalHost against the same data_dir.
SingleWriter ==
    Cardinality({d \in Daemons : localHostState[d] = "Running"}) <= 1

\* Retiring WorkflowHost never kills LocalHost or active chats.
ChatSurvivesWorkflowRetirement ==
    /\ ~retiredWithChat
    /\ \A d \in Daemons :
        (workflowState[d] = "Retired" /\ lockHolder = d) => localHostState[d] = "Running"

\* Once WorkflowHost is Retired, no workflow step can run.
NoWorkflowAfterRetirement ==
    \A d \in Daemons :
        workflowState[d] = "Retired" => ~workflowRunning[d]

=============================================================================
