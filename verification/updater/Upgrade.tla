---------------------------- MODULE Upgrade ----------------------------
\* Which daemon may run while an app and its daemon are updated separately, and
\* when an update may go back. Recovery.tla covers one attempt's journal; this
\* module covers versions, migrations, retries, and app restarts.
EXTENDS Naturals, FiniteSets
CONSTANTS Cases, Faults, Crashes, Bug
VARIABLES case, fault, s
world == <<case, fault>>
vars == <<case, fault, s>>

\* Chat protocol and storage schema of each release.
Protocol(r) == IF r = "new" THEN (IF case = "protocol" THEN 4 ELSE 3)
               ELSE (IF case \in {"both","unknown"} THEN 2 ELSE 3)
Schema(r) == IF r = "new" \/ case \in {"same","protocol"} THEN 11 ELSE 9
\* A daemon from before `release-info` cannot prove what it supports.
Known(r) == ~(case = "unknown" /\ r = "old")
Pending == {"prepared","installed","reserved","launched"}

Init ==
 /\ case \in Cases /\ fault \in Faults
 /\ s = [db |-> Schema("old"), staged |-> "old", procs |-> {"old"}, ready |-> TRUE,
         app |-> "old", gui |-> "old", journal |-> "none", held |-> FALSE,
         pc |-> "idle", goal |-> "new", backup |-> "old", verified |-> FALSE,
         lock |-> FALSE, tries |-> 0, slow |-> 0, failed |-> FALSE,
         crashes |-> 0, wrong |-> FALSE]

At(p) == s.pc = p
\* `goal` is the running app's own release when only its tools are installed.
ToolsOnly == s.goal = s.gui
Serves(r) == Protocol(r) = Protocol(s.gui) /\ Schema(r) = Schema(s.gui)
Stale == fault = "stale"

\* The managed process answers the readiness probe as exactly the goal.
Proven(r) == s.procs = {r} /\ s.ready
Accepts(r) ==
 \/ Bug = "skip" /\ s.procs # {}
 \/ Proven(r) /\ (Bug = "legacy" => Serves(r))

\* RollbackProof: ReleasePlan::check.
CanGoBack ==
 \/ Bug = "legacy"
 \/ /\ Known(s.backup) /\ s.db <= Schema(s.backup) /\ Serves(s.backup)
    /\ ~(s.backup = s.goal /\ ~ToolsOnly)

\* guard_bundled_components
MayRefresh ==
 \/ Bug \in {"legacy","noguard"}
 \/ /\ s.db <= Schema(s.gui)
    /\ Known(s.staged) =>
         /\ Schema(s.staged) <= Schema(s.gui)
         /\ ~(s.journal \in Pending /\ s.staged = "new" /\ s.gui = "old")

\* ---- App ----
GuiStart ==
 /\ UNCHANGED world
 /\ At("off")
 /\ s' = [s EXCEPT !.pc = "idle", !.gui = s.app]
\* The starting app replaces the installed daemon only while none runs, and holds
\* the daemon host lock meanwhile. ServiceStart then starts it.
Refresh ==
 /\ UNCHANGED world
 /\ At("idle") /\ s.staged # s.gui /\ ~s.lock /\ MayRefresh
 /\ s.procs = {} \/ Bug = "eager"
 /\ s' = [s EXCEPT !.staged = s.gui, !.procs = {}, !.ready = FALSE]
\* The user installs the tools of the app, which restarts a running daemon. An
\* earlier attempt may have been interrupted after installing the binary.
InstallTools ==
 /\ UNCHANGED world
 /\ At("idle") /\ (s.staged # s.gui \/ ~(s.procs \subseteq {s.gui})) /\ MayRefresh
 /\ s' = [s EXCEPT !.pc = "apply", !.goal = s.gui, !.backup = s.staged,
          !.tries = 0, !.verified = FALSE]
\* An unchanged, proven daemon is not restarted.
Approve ==
 /\ UNCHANGED world
 /\ At("idle") /\ s.gui = "old" /\ s.db <= Schema("new")
 /\ s' = [s EXCEPT !.pc = "apply", !.goal = "new", !.backup = s.staged, !.tries = 0,
          !.journal = "prepared", !.held = FALSE,
          !.verified = s.staged = "new" /\ Proven("new")]
\* The documented manual step: replace the app by hand and open it.
ManualInstall ==
 /\ UNCHANGED world
 /\ At("idle") /\ s.gui = "old"
 /\ s' = [s EXCEPT !.app = "new", !.gui = "new"]

\* ---- Installing ----
Apply ==
 /\ UNCHANGED world
 /\ At("apply")
 /\ s' = [s EXCEPT !.staged = s.goal, !.pc = IF ToolsOnly THEN "start" ELSE "journal"]
JournalInstalled ==
 /\ UNCHANGED world
 /\ At("journal")
 /\ s' = [s EXCEPT !.journal = "installed", !.pc = IF s.verified THEN "gui" ELSE "start"]
Unload ==
 /\ UNCHANGED world
 /\ At("start")
 /\ s' = [s EXCEPT !.pc = "boot", !.procs = IF Stale THEN @ ELSE {},
          !.ready = Stale /\ @]
\* The daemon host lock lets only one daemon run.
Boot ==
 /\ UNCHANGED world
 /\ At("boot")
 /\ s' = [s EXCEPT !.pc = "wait", !.tries = @ + 1,
          !.procs = IF s.procs = {} THEN {s.staged} ELSE @]
Probe ==
 /\ UNCHANGED world
 /\ At("wait") /\ Accepts(s.goal)
 /\ s' = [s EXCEPT !.pc = IF ToolsOnly THEN "idle" ELSE "gui", !.verified = TRUE,
          !.wrong = @ \/ ~Proven(s.goal)]
\* A slow daemon may still be migrating when the updater gives up.
Timeout ==
 /\ UNCHANGED world
 /\ At("wait") /\ ~Accepts(s.goal)
 /\ fault \in {"daemon","stale"} \/ Bug = "legacy" \/ s.slow < 2
 /\ s' = [s EXCEPT !.slow = IF @ < 2 THEN @ + 1 ELSE @,
          !.pc = IF s.tries < 2 /\ ~ToolsOnly THEN "start" ELSE "check"]
InstallGui ==
 /\ UNCHANGED world
 /\ At("gui") /\ fault # "gui" /\ (fault = "guiOnce" => s.failed)
 /\ s' = [s EXCEPT !.app = "new", !.pc = "reserve"]
GuiFails ==
 /\ UNCHANGED world
 /\ At("gui") /\ (fault = "gui" \/ (fault = "guiOnce" /\ ~s.failed))
 /\ s' = [s EXCEPT !.failed = TRUE, !.pc = "check"]
JournalReserved ==
 /\ UNCHANGED world
 /\ At("reserve") /\ s' = [s EXCEPT !.journal = "reserved", !.pc = "launch"]
JournalLaunched ==
 /\ UNCHANGED world
 /\ At("launch") /\ s' = [s EXCEPT !.journal = "launched", !.pc = "off"]

\* ---- Going back or holding ----
Held(t) == [t EXCEPT !.pc = "idle", !.held = @ \/ ~ToolsOnly,
            !.journal = IF Bug = "forget" /\ ~ToolsOnly THEN "rolled" ELSE @]
Check ==
 /\ UNCHANGED world
 /\ At("check")
 /\ s' = IF CanGoBack THEN [s EXCEPT !.pc = "stop"] ELSE Held(s)
Stop ==
 /\ UNCHANGED world
 /\ At("stop")
 /\ s' = IF Stale THEN Held(s)
         ELSE IF Bug = "unlocked" THEN [s EXCEPT !.pc = "recheck"]
         ELSE [s EXCEPT !.pc = "recheck", !.procs = {}, !.ready = FALSE, !.lock = TRUE]
Recheck ==
 /\ UNCHANGED world
 /\ At("recheck")
 /\ s' = IF CanGoBack \/ Bug = "race"
         THEN [s EXCEPT !.pc = "restore", !.journal = IF ToolsOnly THEN @ ELSE "undo"]
         ELSE Held([s EXCEPT !.lock = FALSE])
Restore ==
 /\ UNCHANGED world
 /\ At("restore")
 /\ s' = [s EXCEPT !.pc = "back", !.staged = s.backup, !.lock = FALSE]
StartOld ==
 /\ UNCHANGED world
 /\ At("back")
 /\ s' = [s EXCEPT !.pc = "rolled", !.ready = IF s.staged \in s.procs THEN @ ELSE FALSE,
          !.procs = IF Bug = "unlocked" THEN @ \cup {s.staged} ELSE {s.staged}]
JournalRolled ==
 /\ UNCHANGED world
 /\ At("rolled")
 /\ s' = [s EXCEPT !.pc = "idle", !.journal = IF ToolsOnly THEN @ ELSE "rolled"]

\* ---- After the restart: reconcile_post_restart_journal ----
Finish ==
 /\ UNCHANGED world
 /\ At("idle") /\ s.gui = "new" /\ s.journal \in {"launched","installed"}
 /\ Accepts("new")
 /\ s' = [s EXCEPT !.journal = "done", !.held = FALSE, !.wrong = @ \/ ~Proven("new")]
Ambiguous ==
 /\ UNCHANGED world
 /\ At("idle") /\ s.gui = "new" /\ s.journal = "reserved"
 /\ s' = [s EXCEPT !.journal = "manual"]

\* ---- Daemon and service manager ----
Migrate ==
 /\ UNCHANGED world
 /\ \E r \in s.procs : s.db < Schema(r)
 /\ ~Stale /\ s' = [s EXCEPT !.db = @ + 1]
Ready ==
 /\ UNCHANGED world
 /\ ~s.ready /\ \E r \in s.procs : s.db = Schema(r) /\ ~(r = "new" /\ fault = "daemon")
 /\ s' = [s EXCEPT !.ready = TRUE]
ServiceStart ==
 /\ UNCHANGED world
 /\ s.procs = {} /\ ~s.lock /\ ~At("boot") /\ ~At("back")
 /\ s' = [s EXCEPT !.procs = {s.staged}]

\* ---- Interruptions ----
Crash ==
 /\ UNCHANGED world
 /\ ~At("off") /\ s.crashes < Crashes
 /\ s' = [s EXCEPT !.pc = "off", !.lock = FALSE, !.verified = FALSE, !.crashes = @ + 1]
DaemonCrash ==
 /\ UNCHANGED world
 /\ s.procs # {} /\ ~Stale /\ s.crashes < Crashes
 /\ s' = [s EXCEPT !.procs = {}, !.ready = FALSE, !.crashes = @ + 1]

Updater == \/ GuiStart \/ Refresh \/ InstallTools \/ Apply \/ JournalInstalled \/ Unload \/ Boot \/ Probe
           \/ InstallGui \/ GuiFails \/ JournalReserved \/ JournalLaunched
           \/ Check \/ Stop \/ Recheck \/ Restore \/ StartOld \/ JournalRolled
           \/ Finish \/ Ambiguous
Daemon == Migrate \/ Ready \/ ServiceStart
Next == Updater \/ Daemon \/ Approve \/ ManualInstall \/ Timeout \/ Crash \/ DaemonCrash
\* The user retries or installs the tools, the service manager restarts the daemon, and in the end
\* replaces an app that no update can replace. Only a proven daemon or a
\* timeout ends the wait, and a timeout is certain only for a lasting fault.
Lasting == fault \in {"daemon","stale"} /\ Timeout
Fairness ==
 /\ WF_vars(Updater)
 /\ WF_vars(Lasting)
 /\ WF_vars(Daemon)
 /\ SF_vars(Approve)
 /\ SF_vars(fault = "gui" /\ ManualInstall)
Spec == Init /\ [][Next]_vars /\ (Bug = "unfair" \/ Fairness)

\* ---- Safety ----
TypeOK ==
 /\ s.db \in 9..11 /\ s.tries \in 0..2 /\ s.procs \subseteq {"old","new"}
 /\ {s.staged, s.app, s.gui, s.goal, s.backup} \subseteq {"old","new"}
\* No daemon runs on, or is installed for, a store it cannot open.
NoIncompatibleStart == \A r \in s.procs : s.db <= Schema(r)
NoIncompatibleRestore == s.db <= Schema(s.staged)
OneOwner == Cardinality(s.procs) + (IF s.lock THEN 1 ELSE 0) <= 1
NoUnverifiedTarget == ~s.wrong
NoFalseSuccess ==
 s.journal = "done" =>
   s.app = "new" /\ s.gui = "new" /\ s.staged = "new" /\ s.db = Schema("new")
\* An old app beside the new daemon always knows which release to finish.
TargetKept ==
 (s.gui = "old" /\ s.app = "old" /\ s.staged = "new") => s.journal \in Pending \cup {"undo"}
HeldKeepsTarget == s.held => s.staged = "new"
SchemaMonotone == [][s'.db >= s.db]_vars
\* Opening the app interrupts no daemon, whatever its release.
StartupKeepsDaemon == [][GuiStart \/ Refresh => s'.procs = s.procs /\ s'.ready = s.ready]_vars

\* The reported incident: an update restored the old daemon on schema 11.
\* Checked only as a negative control of the legacy updater.
NoIncident == ~(s.gui = "old" /\ s.procs = {"old"} /\ s.db = 11 /\ Schema("old") = 9)

\* ---- Liveness ----
Completed == s.gui = "new" /\ s.staged = "new" /\ Proven("new")
\* Without a lasting fault the update completes. A lasting app failure
\* completes through the manual step.
Completes == fault \in {"none","guiOnce","gui"} => <>[]Completed
\* A lasting daemon fault always leads back to an app that can act.
Rests == []<>At("idle")
=============================================================================
