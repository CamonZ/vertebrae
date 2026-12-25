--------------------------- MODULE LocalBackendLifecycle ---------------------------
EXTENDS Naturals

\* Formal model of crates/local-backend/src/lifecycle.rs::step.
\* Phases:
\*   Stopped -> StartingVM -> MigratingLegacy -> ComposeUp -> HealthProbing
\*   -> Ready | Degraded -> Stopping | Resetting
\*
\* Models races between GUI boot (BootStart), manual Start/Stop/Reset clicks,
\* stale PIDs/sockets (staleArtifacts), and mid-startup/mid-teardown crashes.

CONSTANTS
    MaxGen,
    AllowConcurrentOps

VARIABLES
    phase,
    activeOp,
    opGen,
    inFlightStart,
    inFlightStop,
    inFlightReset,
    storagePresent,
    storageDeleting,
    legacyMigrationNeeded,
    staleArtifacts,
    crashed

vars == <<
    phase,
    activeOp,
    opGen,
    inFlightStart,
    inFlightStop,
    inFlightReset,
    storagePresent,
    storageDeleting,
    legacyMigrationNeeded,
    staleArtifacts,
    crashed
>>

Phases == {
    "Stopped",
    "StartingVM",
    "MigratingLegacy",
    "ComposeUp",
    "HealthProbing",
    "Ready",
    "Degraded",
    "Stopping",
    "Resetting"
}

Ops == {"None", "Start", "Stop", "Reset"}

Init ==
    /\ phase = "Stopped"
    /\ activeOp = "None"
    /\ opGen = 0
    /\ inFlightStart = 0
    /\ inFlightStop = 0
    /\ inFlightReset = 0
    /\ storagePresent = FALSE
    /\ storageDeleting = FALSE
    /\ legacyMigrationNeeded = FALSE
    /\ staleArtifacts = FALSE
    /\ crashed = FALSE

\* Helper for BootStart / ManualStartFresh / ManualStartLegacy
StartOp(needsLegacy) ==
    IF activeOp /= "None" THEN
        IF AllowConcurrentOps /\ inFlightStart < 2 /\ opGen < MaxGen THEN
            /\ inFlightStart' = inFlightStart + 1
            /\ opGen' = opGen + 1
            /\ UNCHANGED <<phase, activeOp, inFlightStop, inFlightReset,
                           storagePresent, storageDeleting, legacyMigrationNeeded,
                           staleArtifacts, crashed>>
        ELSE
            /\ UNCHANGED vars
    ELSE IF phase = "Ready" THEN
        /\ UNCHANGED vars
    ELSE
        /\ opGen < MaxGen
        /\ phase' = "StartingVM"
        /\ activeOp' = "Start"
        /\ opGen' = opGen + 1
        /\ inFlightStart' = 1
        /\ legacyMigrationNeeded' = needsLegacy
        /\ crashed' = FALSE
        /\ UNCHANGED <<inFlightStop, inFlightReset, storagePresent,
                       storageDeleting, staleArtifacts>>

\* GUI boot auto-start (ensure_for_startup)
BootStart == /\ TRUE /\ StartOp(FALSE)

\* Manual fresh start click
ManualStartFresh == /\ TRUE /\ StartOp(FALSE)

\* Manual start with legacy vertebrae-dev migration/adoption
ManualStartLegacy == /\ TRUE /\ StartOp(TRUE)

\* VM / container engine bootstrap succeeded and cleaned stale artifacts
VmReady ==
    /\ phase = "StartingVM"
    /\ activeOp = "Start"
    /\ staleArtifacts' = FALSE
    /\ phase' = IF legacyMigrationNeeded THEN "MigratingLegacy" ELSE "ComposeUp"
    /\ UNCHANGED <<activeOp, opGen, inFlightStart, inFlightStop, inFlightReset,
                   storagePresent, storageDeleting, legacyMigrationNeeded, crashed>>

\* VM / engine bootstrap failed
VmFailed ==
    /\ phase = "StartingVM"
    /\ activeOp = "Start"
    /\ phase' = "Degraded"
    /\ activeOp' = "None"
    /\ inFlightStart' = 0
    /\ staleArtifacts' = TRUE
    /\ UNCHANGED <<opGen, inFlightStop, inFlightReset, storagePresent,
                   storageDeleting, legacyMigrationNeeded, crashed>>

\* Legacy adoption/migration succeeded
LegacyMigrated ==
    /\ phase = "MigratingLegacy"
    /\ activeOp = "Start"
    /\ legacyMigrationNeeded' = FALSE
    /\ phase' = "ComposeUp"
    /\ UNCHANGED <<activeOp, opGen, inFlightStart, inFlightStop, inFlightReset,
                   storagePresent, storageDeleting, staleArtifacts, crashed>>

\* Legacy adoption/migration failed
LegacyMigrationFailed ==
    /\ phase = "MigratingLegacy"
    /\ activeOp = "Start"
    /\ phase' = "Degraded"
    /\ activeOp' = "None"
    /\ inFlightStart' = 0
    /\ UNCHANGED <<opGen, inFlightStop, inFlightReset, storagePresent,
                   storageDeleting, legacyMigrationNeeded, staleArtifacts, crashed>>

\* Compose up succeeded; persistent storage volume is now initialized
ComposeStarted ==
    /\ phase = "ComposeUp"
    /\ activeOp = "Start"
    /\ storagePresent' = TRUE
    /\ phase' = "HealthProbing"
    /\ UNCHANGED <<activeOp, opGen, inFlightStart, inFlightStop, inFlightReset,
                   storageDeleting, legacyMigrationNeeded, staleArtifacts, crashed>>

\* Compose up failed
ComposeFailed ==
    /\ phase = "ComposeUp"
    /\ activeOp = "Start"
    /\ phase' = "Degraded"
    /\ activeOp' = "None"
    /\ inFlightStart' = 0
    /\ UNCHANGED <<opGen, inFlightStop, inFlightReset, storagePresent,
                   storageDeleting, legacyMigrationNeeded, staleArtifacts, crashed>>

\* HTTP health probe and backend authentication succeeded
HealthPassed ==
    /\ phase = "HealthProbing"
    /\ activeOp = "Start"
    /\ phase' = "Ready"
    /\ activeOp' = "None"
    /\ inFlightStart' = 0
    /\ UNCHANGED <<opGen, inFlightStop, inFlightReset, storagePresent,
                   storageDeleting, legacyMigrationNeeded, staleArtifacts, crashed>>

\* Health probe timed out or authentication failed
HealthFailed ==
    /\ phase = "HealthProbing"
    /\ activeOp = "Start"
    /\ phase' = "Degraded"
    /\ activeOp' = "None"
    /\ inFlightStart' = 0
    /\ UNCHANGED <<opGen, inFlightStop, inFlightReset, storagePresent,
                   storageDeleting, legacyMigrationNeeded, staleArtifacts, crashed>>

\* Manual Stop click (preserves storage; idempotent when already Stopped)
ManualStop ==
    IF activeOp /= "None" THEN
        IF AllowConcurrentOps /\ inFlightStop < 2 /\ opGen < MaxGen THEN
            /\ inFlightStop' = inFlightStop + 1
            /\ opGen' = opGen + 1
            /\ UNCHANGED <<phase, activeOp, inFlightStart, inFlightReset,
                           storagePresent, storageDeleting, legacyMigrationNeeded,
                           staleArtifacts, crashed>>
        ELSE
            /\ UNCHANGED vars
    ELSE IF phase = "Stopped" THEN
        /\ UNCHANGED vars
    ELSE
        /\ opGen < MaxGen
        /\ phase' = "Stopping"
        /\ activeOp' = "Stop"
        /\ opGen' = opGen + 1
        /\ inFlightStop' = 1
        /\ crashed' = FALSE
        /\ UNCHANGED <<inFlightStart, inFlightReset, storagePresent,
                       storageDeleting, legacyMigrationNeeded, staleArtifacts>>

StopCompleted ==
    /\ phase = "Stopping"
    /\ activeOp = "Stop"
    /\ phase' = "Stopped"
    /\ activeOp' = "None"
    /\ inFlightStop' = 0
    /\ staleArtifacts' = FALSE
    /\ UNCHANGED <<opGen, inFlightStart, inFlightReset, storagePresent,
                   storageDeleting, legacyMigrationNeeded, crashed>>

\* Manual Reset click (teardown + delete storage; forbidden while Start is in flight)
ManualReset ==
    IF activeOp /= "None" THEN
        IF AllowConcurrentOps /\ inFlightReset < 2 /\ opGen < MaxGen THEN
            /\ inFlightReset' = inFlightReset + 1
            /\ storageDeleting' = TRUE
            /\ opGen' = opGen + 1
            /\ UNCHANGED <<phase, activeOp, inFlightStart, inFlightStop,
                           storagePresent, legacyMigrationNeeded,
                           staleArtifacts, crashed>>
        ELSE
            /\ UNCHANGED vars
    ELSE IF phase = "Stopped" /\ ~storagePresent /\ ~staleArtifacts THEN
        /\ UNCHANGED vars
    ELSE
        /\ opGen < MaxGen
        /\ phase' = "Resetting"
        /\ activeOp' = "Reset"
        /\ opGen' = opGen + 1
        /\ inFlightReset' = 1
        /\ storageDeleting' = TRUE
        /\ crashed' = FALSE
        /\ UNCHANGED <<inFlightStart, inFlightStop, storagePresent,
                       legacyMigrationNeeded, staleArtifacts>>

ResetCompleted ==
    /\ phase = "Resetting"
    /\ activeOp = "Reset"
    /\ phase' = "Stopped"
    /\ activeOp' = "None"
    /\ inFlightReset' = 0
    /\ storagePresent' = FALSE
    /\ storageDeleting' = FALSE
    /\ staleArtifacts' = FALSE
    /\ legacyMigrationNeeded' = FALSE
    /\ UNCHANGED <<opGen, inFlightStart, inFlightStop, crashed>>

\* Mid-startup or mid-operation crash at any phase
Crash ==
    /\ activeOp' = "None"
    /\ inFlightStart' = 0
    /\ inFlightStop' = 0
    /\ inFlightReset' = 0
    /\ storageDeleting' = FALSE
    /\ crashed' = TRUE
    /\ phase' = IF phase = "Stopped" THEN "Stopped" ELSE "Degraded"
    /\ staleArtifacts' = IF phase = "Stopped" THEN staleArtifacts ELSE TRUE
    /\ UNCHANGED <<opGen, storagePresent, legacyMigrationNeeded>>

Next ==
    \/ BootStart
    \/ ManualStartFresh
    \/ ManualStartLegacy
    \/ VmReady
    \/ VmFailed
    \/ LegacyMigrated
    \/ LegacyMigrationFailed
    \/ ComposeStarted
    \/ ComposeFailed
    \/ HealthPassed
    \/ HealthFailed
    \/ ManualStop
    \/ StopCompleted
    \/ ManualReset
    \/ ResetCompleted
    \/ Crash

Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ phase \in Phases
    /\ activeOp \in Ops
    /\ opGen \in 0..MaxGen
    /\ inFlightStart \in 0..2
    /\ inFlightStop \in 0..2
    /\ inFlightReset \in 0..2
    /\ storagePresent \in BOOLEAN
    /\ storageDeleting \in BOOLEAN
    /\ legacyMigrationNeeded \in BOOLEAN
    /\ staleArtifacts \in BOOLEAN
    /\ crashed \in BOOLEAN

\* (1) No two concurrent start/stop/reset operations overlap on the same VM/compose stack.
NoConcurrentOperations ==
    inFlightStart + inFlightStop + inFlightReset <= 1

\* (2) Crash at any phase leaves a recoverable state (no stuck lock, no active storage deletion).
CrashLeavesRecoverableState ==
    crashed =>
        /\ phase \in {"Stopped", "Degraded"}
        /\ activeOp = "None"
        /\ inFlightStart = 0
        /\ inFlightStop = 0
        /\ inFlightReset = 0
        /\ ~storageDeleting
        /\ (phase = "Degraded" => staleArtifacts)

\* (3) Teardown/reset never deletes storage while a start is in flight.
NoStorageDeleteDuringStart ==
    ~(inFlightStart > 0 /\ storageDeleting)

\* Active operation tracking stays consistent with phase and teardown idempotency.
PhaseOpConsistent ==
    /\ (phase \in {"StartingVM", "MigratingLegacy", "ComposeUp", "HealthProbing"})
        => (activeOp = "Start" /\ inFlightStart = 1 /\ ~storageDeleting)
    /\ (phase = "Stopping")
        => (activeOp = "Stop" /\ inFlightStop = 1 /\ ~storageDeleting)
    /\ (phase = "Resetting")
        => (activeOp = "Reset" /\ inFlightReset = 1 /\ storageDeleting)
    /\ (phase \in {"Stopped", "Ready", "Degraded"})
        => (activeOp = "None" /\ inFlightStart = 0 /\ inFlightStop = 0 /\ inFlightReset = 0 /\ ~storageDeleting)

=============================================================================
