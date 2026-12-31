---- MODULE AccountSwitch ----
(* Registering a checkout with another account while its daemon runs. Callers of
   scripts/worktree-daemon.py overlap: GUIs that register and start the daemon,
   and a launcher that stops it. Enrollment 0 is none. *)
EXTENDS Naturals, FiniteSets

CONSTANTS
    Callers, Accounts, Changes,
    Restart, \* replacing an enrollment restarts the daemon instead of ensuring it
    Wait     \* a restart waits until the old daemon exited

VARIABLES
    saved,    \* the account in daemon.toml
    changes,
    daemons,  \* running daemons: the account each connects as, and its phase
    pc, held

vars == <<saved, changes, daemons, pc, held>>

Slots == {1, 2}
None == [account |-> 0, phase |-> "none"]
Live == {s \in Slots : daemons[s].phase # "none"}

Init == /\ saved = 0 /\ changes = 0 /\ held = 0
        /\ daemons = [s \in Slots |-> None]
        /\ pc = [c \in Callers |-> "idle"]

\* daemon.lock serializes registrations, so saving is one step.
Register(c, account) ==
    /\ pc[c] = "idle" /\ changes < Changes
    /\ saved' = account /\ changes' = changes + 1
    /\ pc' = [pc EXCEPT ![c] = IF Restart /\ saved # 0 THEN "restart" ELSE "ensure"]
    /\ UNCHANGED <<daemons, held>>

Ask(c, action) ==
    /\ pc[c] = "idle" /\ pc' = [pc EXCEPT ![c] = action]
    /\ UNCHANGED <<saved, changes, daemons, held>>

\* The control lock is held from here to the end of the action.
Begin(c) ==
    /\ held = 0 /\ held' = c
    /\ \/ /\ pc[c] = "ensure"
          /\ pc' = [pc EXCEPT ![c] = IF Live = {} THEN "start" ELSE "done"]
          /\ UNCHANGED daemons
       \/ /\ pc[c] \in {"restart", "stop"}
          /\ daemons' = [s \in Slots |-> IF s \in Live
                                         THEN [daemons[s] EXCEPT !.phase = "stopping"]
                                         ELSE None]
          /\ pc' = [pc EXCEPT ![c] = IF pc[c] = "stop" THEN "stopping"
                                     ELSE IF Wait THEN "restarting" ELSE "start"]
    /\ UNCHANGED <<saved, changes>>

Stopped(c) ==
    /\ pc[c] \in {"restarting", "stopping"} /\ Live = {}
    /\ pc' = [pc EXCEPT ![c] = IF pc[c] = "restarting" THEN "start" ELSE "done"]
    /\ UNCHANGED <<saved, changes, daemons, held>>

\* The daemon did not stop in time. It exits later and nothing replaces it.
GiveUp(c) ==
    /\ pc[c] \in {"restarting", "stopping"} /\ Live # {}
    /\ pc' = [pc EXCEPT ![c] = "done"]
    /\ UNCHANGED <<saved, changes, daemons, held>>

Start(c) ==
    /\ pc[c] = "start" /\ pc' = [pc EXCEPT ![c] = "done"]
    /\ \E s \in Slots \ Live :
         daemons' = [daemons EXCEPT ![s] = [account |-> saved, phase |-> "running"]]
    /\ UNCHANGED <<saved, changes, held>>

Finish(c) ==
    /\ held = c /\ pc[c] = "done" /\ held' = 0 /\ pc' = [pc EXCEPT ![c] = "idle"]
    /\ UNCHANGED <<saved, changes, daemons>>

Exit(s) ==
    /\ daemons[s].phase = "stopping" /\ daemons' = [daemons EXCEPT ![s] = None]
    /\ UNCHANGED <<saved, changes, pc, held>>

\* A daemon without an enrollment polls for one.
Enroll(s) ==
    /\ daemons[s] = [account |-> 0, phase |-> "running"] /\ saved # 0
    /\ daemons' = [daemons EXCEPT ![s].account = saved]
    /\ UNCHANGED <<saved, changes, pc, held>>

Next ==
    \/ \E c \in Callers :
         \/ \E account \in 1..Accounts : Register(c, account)
         \/ \E action \in {"ensure", "stop"} : Ask(c, action)
         \/ Begin(c) \/ Stopped(c) \/ GiveUp(c) \/ Start(c) \/ Finish(c)
    \/ \E s \in Slots : Exit(s) \/ Enroll(s)

OneDaemon == Cardinality(Live) <= 1

\* Once every caller is done, a daemon that takes runs does so for the saved
\* account. An unenrolled daemon is about to read it.
NoStaleAccount ==
    (\A c \in Callers : pc[c] = "idle") =>
        \A s \in Slots : daemons[s].phase = "running" => daemons[s].account \in {0, saved}
====
