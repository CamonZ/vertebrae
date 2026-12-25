---- MODULE RealtimeReconnect ----
(*
 * Formal model of the Sacrum Phoenix WebSocket realtime connection lifecycle
 * in crates/sacrum-realtime/src/state_machine.rs.
 *
 * State machine:
 *   Disconnected -> Connecting(gen) -> Joining(gen) -> Joined(gen)
 *     -> Reconnecting(backoff) | SwitchingProject(gen + 1)
 *
 * Proves:
 *   1. MonotonicJoinGeneration: join generation never regresses and matches
 *      current_gen whenever Joined.
 *   2. NoStaleEventLeak: any in-flight frame with gen < current_gen (including
 *      frames from project A arriving after switching to project B) is dropped.
 *   3. ResyncOnReconnect: every Disconnect -> Reconnect transition clears
 *      needs_resync and missed_events by emitting a resync/recovery signal
 *      before returning to Joined.
 *   4. BoundedBackoff: reconnect backoff stays within 0..MaxBackoff.
 *)
EXTENDS Naturals, FiniteSets

CONSTANTS
    Projects,
    MaxGen,
    MaxBackoff,
    CheckGenGuard

VARIABLES
    phase,
    current_gen,
    last_joined_gen,
    active_project,
    backoff,
    needs_resync,
    missed_events,
    resync_count,
    stale_leaked,
    in_flight

vars == <<
    phase,
    current_gen,
    last_joined_gen,
    active_project,
    backoff,
    needs_resync,
    missed_events,
    resync_count,
    stale_leaked,
    in_flight
>>

Phases == {
    "Disconnected",
    "Connecting",
    "Joining",
    "Joined",
    "Reconnecting",
    "SwitchingProject"
}

Frames == [gen : 1..MaxGen, project : Projects]

NextBackoff(b) ==
    IF b = 0 THEN
        IF MaxBackoff > 0 THEN 1 ELSE 0
    ELSE IF b < MaxBackoff THEN
        b + 1
    ELSE
        MaxBackoff

Init ==
    /\ phase = "Disconnected"
    /\ current_gen = 0
    /\ last_joined_gen = 0
    /\ active_project = "none"
    /\ backoff = 0
    /\ needs_resync = FALSE
    /\ missed_events = FALSE
    /\ resync_count = 0
    /\ stale_leaked = FALSE
    /\ in_flight = {}

(* crates/sacrum-realtime/src/state_machine.rs::step_connect *)
Connect ==
    \E p \in Projects :
        /\ phase = "Disconnected"
        /\ current_gen < MaxGen
        /\ phase' = "Connecting"
        /\ current_gen' = current_gen + 1
        /\ active_project' = p
        /\ backoff' = 0
        /\ UNCHANGED <<last_joined_gen, needs_resync, missed_events, resync_count, stale_leaked, in_flight>>

(* crates/sacrum-realtime/src/state_machine.rs::step_socket_opened *)
SocketOpened ==
    /\ phase = "Connecting"
    /\ active_project \in Projects
    /\ phase' = "Joining"
    /\ UNCHANGED <<current_gen, last_joined_gen, active_project, backoff, needs_resync, missed_events, resync_count, stale_leaked, in_flight>>

(* crates/sacrum-realtime/src/state_machine.rs::step_failure (OpenFailed) *)
OpenFailed ==
    /\ phase = "Connecting"
    /\ phase' = "Reconnecting"
    /\ backoff' = NextBackoff(backoff)
    /\ UNCHANGED <<current_gen, last_joined_gen, active_project, needs_resync, missed_events, resync_count, stale_leaked, in_flight>>

(* crates/sacrum-realtime/src/state_machine.rs::step_join_ack *)
JoinAck ==
    /\ phase = "Joining"
    /\ active_project \in Projects
    /\ phase' = "Joined"
    /\ last_joined_gen' = current_gen
    /\ backoff' = 0
    /\ resync_count' = IF needs_resync THEN resync_count + 1 ELSE resync_count
    /\ needs_resync' = FALSE
    /\ missed_events' = FALSE
    /\ UNCHANGED <<current_gen, active_project, stale_leaked, in_flight>>

(* crates/sacrum-realtime/src/state_machine.rs::step_failure (JoinFailed) *)
JoinFailed ==
    /\ phase = "Joining"
    /\ phase' = "Reconnecting"
    /\ backoff' = NextBackoff(backoff)
    /\ UNCHANGED <<current_gen, last_joined_gen, active_project, needs_resync, missed_events, resync_count, stale_leaked, in_flight>>

(* crates/sacrum-realtime/src/state_machine.rs::step_disconnect *)
Disconnect ==
    /\ phase = "Joined"
    /\ phase' = "Reconnecting"
    /\ backoff' = IF MaxBackoff > 0 THEN 1 ELSE 0
    /\ needs_resync' = TRUE
    /\ UNCHANGED <<current_gen, last_joined_gen, active_project, missed_events, resync_count, stale_leaked, in_flight>>

(* crates/sacrum-realtime/src/state_machine.rs::step_miss_event *)
MissEventDuringDisconnect ==
    /\ phase \in {"Reconnecting", "Connecting", "Joining"}
    /\ needs_resync = TRUE
    /\ missed_events = FALSE
    /\ missed_events' = TRUE
    /\ UNCHANGED <<phase, current_gen, last_joined_gen, active_project, backoff, needs_resync, resync_count, stale_leaked, in_flight>>

(* crates/sacrum-realtime/src/state_machine.rs::step_retry_connect *)
RetryConnect ==
    /\ phase = "Reconnecting"
    /\ active_project \in Projects
    /\ current_gen < MaxGen
    /\ phase' = "Connecting"
    /\ current_gen' = current_gen + 1
    /\ UNCHANGED <<last_joined_gen, active_project, backoff, needs_resync, missed_events, resync_count, stale_leaked, in_flight>>

(* crates/sacrum-realtime/src/state_machine.rs::step_switch_project *)
SwitchProject ==
    \E p \in Projects :
        /\ phase \in {"Connecting", "Joining", "Joined", "Reconnecting"}
        /\ p /= active_project
        /\ current_gen < MaxGen
        /\ phase' = "SwitchingProject"
        /\ active_project' = p
        /\ current_gen' = current_gen + 1
        /\ backoff' = 0
        /\ UNCHANGED <<last_joined_gen, needs_resync, missed_events, resync_count, stale_leaked, in_flight>>

(* crates/sacrum-realtime/src/state_machine.rs::step_complete_switch *)
CompleteSwitch ==
    /\ phase = "SwitchingProject"
    /\ active_project \in Projects
    /\ phase' = "Connecting"
    /\ UNCHANGED <<current_gen, last_joined_gen, active_project, backoff, needs_resync, missed_events, resync_count, stale_leaked, in_flight>>

(* crates/sacrum-realtime/src/state_machine.rs::step_server_send_frame *)
ServerSendFrame ==
    /\ phase = "Joined"
    /\ active_project \in Projects
    /\ in_flight' = in_flight \cup {[gen |-> current_gen, project |-> active_project]}
    /\ UNCHANGED <<phase, current_gen, last_joined_gen, active_project, backoff, needs_resync, missed_events, resync_count, stale_leaked>>

(* crates/sacrum-realtime/src/state_machine.rs::step_receive_frame *)
ReceiveFrame ==
    \E f \in in_flight :
        /\ phase = "Joined"
        /\ in_flight' = in_flight \ {f}
        /\ IF CheckGenGuard THEN
               IF f.gen < current_gen \/ f.project /= active_project THEN
                   stale_leaked' = stale_leaked
               ELSE
                   stale_leaked' = stale_leaked
           ELSE
               stale_leaked' = (stale_leaked \/ f.gen < current_gen \/ f.project /= active_project)
        /\ UNCHANGED <<phase, current_gen, last_joined_gen, active_project, backoff, needs_resync, missed_events, resync_count>>

(* crates/sacrum-realtime/src/state_machine.rs::step_drop_stale_frame *)
DropStaleFrame ==
    \E f \in in_flight :
        /\ phase /= "Joined"
        /\ in_flight' = in_flight \ {f}
        /\ UNCHANGED <<phase, current_gen, last_joined_gen, active_project, backoff, needs_resync, missed_events, resync_count, stale_leaked>>

(* crates/sacrum-realtime/src/state_machine.rs::step (Shutdown) *)
Shutdown ==
    /\ phase /= "Disconnected"
    /\ phase' = "Disconnected"
    /\ active_project' = "none"
    /\ backoff' = 0
    /\ needs_resync' = FALSE
    /\ missed_events' = FALSE
    /\ UNCHANGED <<current_gen, last_joined_gen, resync_count, stale_leaked, in_flight>>

Next ==
    \/ Connect
    \/ SocketOpened
    \/ OpenFailed
    \/ JoinAck
    \/ JoinFailed
    \/ Disconnect
    \/ MissEventDuringDisconnect
    \/ RetryConnect
    \/ SwitchProject
    \/ CompleteSwitch
    \/ ServerSendFrame
    \/ ReceiveFrame
    \/ DropStaleFrame
    \/ Shutdown

Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ phase \in Phases
    /\ current_gen \in 0..MaxGen
    /\ last_joined_gen \in 0..MaxGen
    /\ active_project \in Projects \cup {"none"}
    /\ backoff \in 0..MaxBackoff
    /\ needs_resync \in BOOLEAN
    /\ missed_events \in BOOLEAN
    /\ resync_count \in 0..MaxGen
    /\ stale_leaked \in BOOLEAN
    /\ in_flight \subseteq Frames

MonotonicJoinGeneration ==
    /\ last_joined_gen <= current_gen
    /\ (phase = "Joined") => (last_joined_gen = current_gen /\ current_gen > 0)

NoStaleEventLeak ==
    ~stale_leaked

ResyncOnReconnect ==
    (phase = "Joined") => (~needs_resync /\ ~missed_events)

BoundedBackoff ==
    backoff <= MaxBackoff

JoinedHasActiveProject ==
    (phase = "Joined") => (active_project \in Projects)

====
