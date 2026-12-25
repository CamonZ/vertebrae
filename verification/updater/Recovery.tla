---------------------------- MODULE Recovery ----------------------------
EXTENDS Naturals
CONSTANTS Cases, Bug, Stop
VARIABLE scenario, s
vars == <<scenario, s>>
Terminal == {"done","manual","deferred","rolled","checkpoint"}
Init ==
 /\ scenario \in Cases
 /\ s = [journal |-> "idle", owner |-> IF scenario = "unknown" THEN "unknown" ELSE "detached",
         entrants |-> {}, saved |-> FALSE, installed |-> 0, backup |-> TRUE,
         tries |-> 0, calls |-> 0, daemon |-> 0, healthy |-> FALSE, issued |-> FALSE, early |-> FALSE, launches |-> 0, gui |-> 0,
         restored |-> {}, ipc |-> FALSE, crashed |-> FALSE, ambiguous |-> FALSE, down |-> FALSE,
         unsafe |-> FALSE, lost |-> FALSE, verified |-> FALSE]
At(j) == s.journal = j
Authorized == scenario \notin {"unsigned","unapproved"}
Safe == scenario \notin {"active","unknown","disabled"}
Write(j) == s' = [s EXCEPT !.journal = j]
\* Two approval callbacks race for a durable attempt claim.
Claim ==
 /\ Authorized \/ Bug = "trust"
 /\ At("idle") \/ (Bug = "race" /\ At("claimed"))
 /\ \E i \in {1,2} \ s.entrants :
     s' = [s EXCEPT !.entrants = @ \cup {i}, !.journal = "claimed"]
Snapshot ==
 /\ At("claimed") /\ Safe /\ ~s.saved
 /\ s' = [s EXCEPT !.saved = TRUE]
Activate ==
 /\ At("prepared") /\ s.installed = 0
 /\ s' = [s EXCEPT !.installed = 1, !.backup = Bug # "discard"]
\* Identified idle owner acknowledges shutdown and releases the lock.
Drain ==
 /\ (At("installed") \/ (At("claimed") /\ Bug = "force"))
 /\ s.owner \in {"unknown","detached"}
 /\ s' = [s EXCEPT !.owner = "free", !.unsafe = ~Safe, !.lost = scenario = "active"]
Budget ==
 /\ At("installed") /\ s.owner = "free" /\ s.calls = s.tries /\ s.tries < 2
 /\ s' = [s EXCEPT !.tries = @ + 1]
Repair ==
 /\ At("installed") /\ s.owner = "free" /\ s.calls < s.tries
 /\ s' = [s EXCEPT !.calls = @ + 1,
          !.owner = IF scenario \in {"rollback","failedRollback"} \/
                      (scenario = "lwcr" /\ s.calls = 0)
                   THEN "free" ELSE "managed"]
Probe ==
 /\ s.owner = "managed" /\ ~s.healthy
 /\ s' = [s EXCEPT !.healthy = TRUE, !.daemon = s.installed]
Rollback ==
 /\ At("undo") /\ s.installed = 1 /\ scenario # "failedRollback"
 /\ s' = [s EXCEPT !.installed = 0]
StartOld ==
 /\ At("undo") /\ s.installed = 0 /\ s.owner = "free"
 /\ s' = [s EXCEPT !.owner = "managed"]
VerifyOld ==
 /\ At("undo") /\ s.installed = 0 /\ s.healthy /\ ~s.verified
 /\ s' = [s EXCEPT !.verified = TRUE]
Launch ==
 /\ At("reserved") /\ (s.healthy \/ Bug = "early")
 /\ s' = [s EXCEPT !.issued = TRUE, !.early = ~s.healthy, !.launches = @ + 1, !.gui = IF scenario = "stale" THEN 0 ELSE 1]
Restore ==
 /\ At("launched") /\ s.gui = 1
 /\ \E item \in {"drafts","tabs","conversation"} \ s.restored :
      s' = [s EXCEPT !.restored = @ \cup {item}]
Connect ==
 /\ At("launched") /\ s.gui = 1 /\ s.healthy /\ ~s.ipc
 /\ s' = [s EXCEPT !.ipc = TRUE]
Ready == s.ipc /\ s.restored = {"drafts","tabs","conversation"} /\ s.gui = 1
\* Durable writes follow observed effects except the write-ahead launch token.
Journal ==
 \/ /\ At("idle") /\ ~Authorized /\ Write("deferred")
 \/ /\ At("claimed") /\ ~Safe /\ Write("deferred")
 \/ /\ At("claimed") /\ s.saved /\ Write(IF scenario = "disk" THEN "manual" ELSE "prepared")
 \/ /\ At("prepared") /\ s.installed = 1 /\ Write(IF Stop = "install" THEN "checkpoint" ELSE "installed")
 \/ /\ At("installed") /\ s.calls = 2 /\ s.owner = "free" /\ Write("undo")
 \/ /\ At("undo") /\ scenario = "failedRollback" /\ Write("manual")
 \/ /\ At("undo") /\ s.healthy /\ s.verified /\ Write("rolled")
 \/ /\ At("installed") /\ (s.healthy \/ Bug = "early")
    /\ Write(IF Stop = "daemon" THEN "checkpoint" ELSE "reserved")
 \/ /\ At("reserved") /\ s.issued /\ Write("launched")
 \/ /\ At("launched") /\ s.gui = 0 /\ Write("manual")
 \/ /\ At("launched") /\ (Ready \/ Bug = "skip") /\ Write("done")
\* Reservation is consumed in memory immediately. A volatile token permits replay.
Reboot ==
 /\ ~s.crashed
 /\ s' = [s EXCEPT !.crashed = TRUE, !.down = TRUE, !.ambiguous = At("reserved"), !.ipc = FALSE,
          !.healthy = FALSE, !.restored = {},
          !.issued = FALSE,
          !.journal = IF At("reserved") /\ Bug = "volatile" THEN "installed" ELSE @]
Recover ==
 /\ s.down
 /\ s' = [s EXCEPT !.down = FALSE,
          !.journal = IF At("reserved") THEN "manual" ELSE @]
DaemonCrash ==
 /\ scenario = "daemonCrash" /\ s.healthy /\ ~s.crashed
 /\ s' = [s EXCEPT !.owner = "free", !.healthy = FALSE, !.ipc = FALSE,
          !.crashed = TRUE]
Reacquire ==
 /\ scenario = "daemonCrash" /\ s.owner = "free" /\ s.crashed
 /\ s.journal \in {"reserved","launched"}
 /\ s' = [s EXCEPT !.owner = "managed"]
Finished == s.journal \in Terminal
Step ==
 /\ ~Finished /\ UNCHANGED scenario
 /\ Recover \/ (~s.down /\ (Claim \/ Snapshot \/ Activate \/ Drain \/ Budget \/ Repair \/ Probe
       \/ Rollback \/ StartOld \/ VerifyOld \/ (Launch /\ ~s.issued) \/ Restore \/ Connect
       \/ Journal \/ Reboot \/ DaemonCrash \/ Reacquire))
Spec == Init /\ [][Step \/ (Finished /\ UNCHANGED vars)]_vars /\ (Bug = "unfair" \/ WF_vars(Step))
TypeOK == s.calls <= s.tries /\ s.tries \in 0..2 /\ s.installed \in 0..1 /\ s.gui \in 0..1
Trusted == s.entrants = {} \/ Authorized
Single == s.entrants # {1,2}
Recoverable == s.backup
Ownership == ~s.unsafe /\ ~s.lost /\ (Safe \/ (s.tries = 0 /\ s.installed = 0 /\ s.launches = 0))
Once == s.launches <= 1
HealthyFirst == ~s.early
Success == ~At("done") \/ (Ready /\ s.installed = 1 /\ s.healthy /\
           s.owner = "managed" /\ s.daemon = s.gui /\ s.saved /\ s.launches = 1)
Verified == ~At("rolled") \/ (s.verified /\ s.healthy /\ s.daemon = 0 /\ s.installed = 0)
Outcome ==
 /\ (At("deferred") => (~Safe \/ ~Authorized) /\ s.installed = 0)
 /\ (At("manual") => scenario \in {"disk","failedRollback","stale"} \/ s.ambiguous)
 /\ (At("checkpoint") => s.installed = 1 /\ (Stop = "install" \/ s.healthy))
Progress == <>Finished
RollbackProgress == (Stop # "install" /\ scenario = "rollback") => <>At("rolled")
Happy == (Authorized /\ Safe /\ scenario \in {"ok","lwcr","daemonCrash"}) =>
         <>(At("done") \/ At("checkpoint") \/ (s.ambiguous /\ At("manual")))
=============================================================================
