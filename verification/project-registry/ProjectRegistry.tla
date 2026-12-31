-------------------------- MODULE ProjectRegistry --------------------------
(* Processes read and change the projects of one installation while its      *)
(* daemon creates the tables, power fails and old databases are restored.    *)
(* README.md maps the actions to the code.                                   *)
EXTENDS Naturals

CONSTANTS
    Processes,
    Slugs,
    Checkouts,    \* what a slug may be registered with, as numbers above 0
    Rechecks,     \* a change to the file looks for the tables again under the lock
    LocksFile,    \* nobody changes the file during an import
    ImportsOnce,  \* an import looks for the mark again inside its transaction
    MarksAtomic   \* the copy and its mark commit together

VARIABLES
    file,         \* [projects] of config.toml
    tables,       \* the daemon has created the tables
    marked,       \* the mark that the file was copied
    rows,         \* the projects in the database
    lock,         \* who holds config.lock, exclusively or shared
    pc,
    op,           \* what each process is doing
    truth,        \* what was registered and removed so far, by commit
    valid,        \* the truths since each process began
    result,       \* what each process read
    backup        \* an earlier state of the database

vars == <<file, tables, marked, rows, lock, pc, op, truth, valid, result, backup>>
disk == <<file, tables, marked, rows>>

Absent == 0
Projects == [Slugs -> {Absent} \cup Checkouts]
None == [s \in Slugs |-> Absent]
Read == [kind |-> "read"]
Changes == [kind : {"change"}, slug : Slugs, to : {Absent} \cup Checkouts]

TypeOK ==
    /\ file \in Projects
    /\ rows \in Projects
    /\ truth \in Projects
    /\ tables \in BOOLEAN
    /\ marked \in BOOLEAN
    /\ lock \in {"free"} \cup Processes
    /\ pc \in [Processes -> {"idle", "open", "wait", "locked", "save", "readFile", "check",
                             "waitImport", "import", "copy", "use"}]

Init ==
    /\ file \in Projects
    /\ tables = FALSE
    /\ marked = FALSE
    /\ rows = None
    /\ lock = "free"
    /\ pc = [p \in Processes |-> "idle"]
    /\ op = [p \in Processes |-> Read]
    /\ truth = file
    /\ valid = [p \in Processes |-> {}]
    /\ result = [p \in Processes |-> None]
    /\ backup = [tables |-> FALSE, marked |-> FALSE, rows |-> None]

Go(p, to) == pc' = [pc EXCEPT ![p] = to]

\* An idle process keeps nothing, so that equal situations are equal states.
Finish(p, now) ==
    /\ Go(p, "idle")
    /\ op' = [op EXCEPT ![p] = Read]
    /\ truth' = now
    /\ valid' = [q \in Processes |->
                    IF q = p \/ pc[q] = "idle" THEN {} ELSE valid[q] \cup {now}]

Begin(p) ==
    /\ pc[p] = "idle"
    /\ op' = [op EXCEPT ![p] = Read]
    /\ Go(p, "open")
    /\ valid' = [valid EXCEPT ![p] = {truth}]
    /\ UNCHANGED <<disk, lock, truth, result, backup>>

BeginChange(p) ==
    /\ pc[p] = "idle"
    /\ \E change \in Changes : op' = [op EXCEPT ![p] = change]
    /\ Go(p, "open")
    /\ valid' = [valid EXCEPT ![p] = {truth}]
    /\ UNCHANGED <<disk, lock, truth, result, backup>>

Open(p) ==
    /\ pc[p] = "open"
    /\ Go(p, IF tables THEN "check" ELSE IF op[p] = Read THEN "readFile" ELSE "wait")
    /\ UNCHANGED <<disk, lock, op, truth, valid, result, backup>>

ReadFile(p) ==
    /\ pc[p] = "readFile"
    /\ result' = [result EXCEPT ![p] = file]
    /\ Go(p, "use")
    /\ UNCHANGED <<disk, lock, op, truth, valid, backup>>

LockFile(p) ==
    /\ pc[p] = "wait"
    /\ lock = "free"
    /\ lock' = p
    /\ Go(p, "locked")
    /\ UNCHANGED <<disk, op, truth, valid, result, backup>>

LookAgain(p) ==
    /\ pc[p] = "locked"
    /\ LET moved == Rechecks /\ tables IN
        /\ lock' = IF moved THEN "free" ELSE lock
        /\ Go(p, IF moved THEN "check" ELSE "save")
    /\ UNCHANGED <<disk, op, truth, valid, result, backup>>

SaveFile(p) ==
    /\ pc[p] = "save"
    /\ file' = [file EXCEPT ![op[p].slug] = op[p].to]
    /\ lock' = "free"
    /\ Finish(p, [truth EXCEPT ![op[p].slug] = op[p].to])
    /\ UNCHANGED <<tables, marked, rows, result, backup>>

CheckMark(p) ==
    /\ pc[p] = "check"
    /\ Go(p, IF marked THEN "use" ELSE "waitImport")
    /\ result' = IF marked /\ op[p] = Read THEN [result EXCEPT ![p] = rows] ELSE result
    /\ UNCHANGED <<disk, lock, op, truth, valid, backup>>

\* The copy is of the file as it is read here.
LockImport(p) ==
    /\ pc[p] = "waitImport"
    /\ LocksFile => lock = "free"
    /\ lock' = IF LocksFile THEN p ELSE lock
    /\ result' = [result EXCEPT ![p] = file]
    /\ Go(p, "import")
    /\ UNCHANGED <<disk, op, truth, valid, backup>>

Release(p) == lock' = IF lock = p THEN "free" ELSE lock

Import(p) ==
    /\ pc[p] = "import"
    /\ MarksAtomic
    /\ IF ImportsOnce /\ marked
       THEN UNCHANGED <<rows, marked>>
       ELSE rows' = result[p] /\ marked' = TRUE
    /\ Release(p)
    /\ Go(p, "check")
    /\ UNCHANGED <<file, tables, op, truth, valid, result, backup>>

MarkFirst(p) ==
    /\ pc[p] = "import"
    /\ ~MarksAtomic
    /\ marked' = TRUE
    /\ Go(p, "copy")
    /\ UNCHANGED <<file, tables, rows, lock, op, truth, valid, result, backup>>

CopyLater(p) ==
    /\ pc[p] = "copy"
    /\ rows' = result[p]
    /\ Release(p)
    /\ Go(p, "check")
    /\ UNCHANGED <<file, tables, marked, op, truth, valid, result, backup>>

ChangeRow(p) ==
    /\ pc[p] = "use"
    /\ op[p] # Read
    /\ rows' = [rows EXCEPT ![op[p].slug] = op[p].to]
    /\ Finish(p, [truth EXCEPT ![op[p].slug] = op[p].to])
    /\ result' = [result EXCEPT ![p] = None]
    /\ UNCHANGED <<file, tables, marked, lock, backup>>

Return(p) ==
    /\ pc[p] = "use"
    /\ op[p] = Read
    /\ Finish(p, truth)
    /\ result' = [result EXCEPT ![p] = None]
    /\ UNCHANGED <<disk, lock, backup>>

\* A killed process loses its locks and whatever it had not committed.
Killed(processes) ==
    /\ pc' = [p \in Processes |-> IF p \in processes THEN "idle" ELSE pc[p]]
    /\ op' = [p \in Processes |-> IF p \in processes THEN Read ELSE op[p]]
    /\ valid' = [p \in Processes |-> IF p \in processes THEN {} ELSE valid[p]]
    /\ result' = [p \in Processes |-> IF p \in processes THEN None ELSE result[p]]
    /\ lock' = IF lock \in processes THEN "free" ELSE lock

Kill(p) ==
    /\ pc[p] # "idle"
    /\ Killed({p})
    /\ UNCHANGED <<disk, truth, backup>>

PowerLoss ==
    /\ \E p \in Processes : pc[p] # "idle"
    /\ Killed(Processes)
    /\ UNCHANGED <<disk, truth, backup>>

CreateTables ==
    /\ ~tables
    /\ tables' = TRUE
    /\ UNCHANGED <<file, marked, rows, lock, pc, op, truth, valid, result, backup>>

BackUp ==
    /\ backup' = [tables |-> tables, marked |-> marked, rows |-> rows]
    /\ UNCHANGED <<disk, lock, pc, op, truth, valid, result>>

\* Whatever only the replaced database held is gone, as the user asked.
Restore ==
    /\ \A p \in Processes : pc[p] = "idle"
    /\ tables' = backup.tables
    /\ marked' = backup.marked
    /\ rows' = backup.rows
    /\ truth' = IF backup.marked THEN backup.rows ELSE file
    /\ UNCHANGED <<file, lock, pc, op, valid, result, backup>>

Step(p) ==
    \/ Begin(p) \/ BeginChange(p) \/ Open(p) \/ ReadFile(p)
    \/ LockFile(p) \/ LookAgain(p) \/ SaveFile(p)
    \/ CheckMark(p) \/ LockImport(p) \/ Import(p) \/ MarkFirst(p) \/ CopyLater(p)
    \/ ChangeRow(p) \/ Return(p) \/ Kill(p)

Next == (\E p \in Processes : Step(p)) \/ PowerLoss \/ CreateTables \/ BackUp \/ Restore

Spec == Init /\ [][Next]_vars

\* Exactly what was registered is there, in the one place that counts.
NothingLost == truth = IF marked THEN rows ELSE file
ReadsAreCurrent == \A p \in Processes : pc[p] = "use" /\ op[p] = Read => result[p] \in valid[p]
MarkNeedsTables == marked => tables

\* Once copied, the file is never written, by an import or by a change.
OneWriter == [][marked /\ marked' => file' = file]_vars
=============================================================================
