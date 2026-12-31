-------------------------- MODULE SchemaMigration --------------------------
(* An older release runs `schema::migrate_to` on a store that newer releases  *)
(* may migrate at any moment. README.md maps the actions to the code.         *)
EXTENDS Naturals

CONSTANTS
    Older,      \* newest schema the older release knows
    Newest,     \* newest schema of any release
    Rechecks,   \* the older release refuses a newer schema it reads under the lock
    Exclusive   \* the version is read under the write lock, so nobody else commits

VARIABLES
    stored,     \* PRAGMA user_version
    lock,       \* who holds the SQLite write lock
    pc,         \* where the older release is
    seen        \* the last version it read or committed

vars == <<stored, lock, pc, seen>>

Done == {"accepted", "refused"}

TypeOK ==
    /\ stored \in 0..Newest
    /\ lock \in {"none", "older", "newer"}
    /\ pc \in {"closed", "waiting", "locked", "migrating"} \cup Done
    /\ seen \in 0..Newest

Init ==
    /\ stored \in 0..Newest
    /\ lock = "none"
    /\ pc = "closed"
    /\ seen = 0

Open ==
    /\ pc = "closed"
    /\ seen' = stored
    /\ pc' = IF stored > Older THEN "refused"
             ELSE IF stored = Older THEN "accepted" ELSE "waiting"
    /\ UNCHANGED <<stored, lock>>

OlderBegin ==
    /\ pc = "waiting"
    /\ lock = "none"
    /\ lock' = "older"
    /\ pc' = "locked"
    /\ UNCHANGED <<stored, seen>>

\* A version that moved means that the migration it was about to run is done.
Recheck ==
    /\ pc = "locked"
    /\ seen' = stored
    /\ pc' = IF Rechecks /\ stored > Older THEN "refused"
             ELSE IF stored >= Older THEN "accepted"
             ELSE IF stored > seen THEN "waiting" ELSE "migrating"
    /\ lock' = IF pc' = "migrating" \/ lock # "older" THEN lock ELSE "none"
    /\ UNCHANGED stored

OlderCommit ==
    /\ pc = "migrating"
    /\ lock = "older"
    /\ stored' = seen + 1
    /\ seen' = seen + 1
    /\ lock' = "none"
    /\ pc' = IF seen + 1 = Older THEN "accepted" ELSE "waiting"

NewerBegin ==
    /\ stored < Newest
    /\ lock = "none"
    /\ lock' = "newer"
    /\ UNCHANGED <<stored, pc, seen>>

NewerCommit ==
    /\ lock = "newer"
    /\ stored' = stored + 1
    /\ lock' = "none"
    /\ UNCHANGED <<pc, seen>>

\* Without exclusion a newer release commits between the older one's read and write.
NewerIntrudes ==
    /\ ~Exclusive
    /\ lock = "older"
    /\ stored < Newest
    /\ stored' = stored + 1
    /\ UNCHANGED <<lock, pc, seen>>

OlderStep == Open \/ OlderBegin \/ Recheck \/ OlderCommit
Next == OlderStep \/ NewerBegin \/ NewerCommit \/ NewerIntrudes

Spec == Init /\ [][Next]_vars /\ WF_vars(OlderStep) /\ WF_vars(NewerCommit)

AcceptsOnlyKnownSchemas == pc = "accepted" => seen <= Older
RefusesOnlyNewerSchemas == pc = "refused" => seen > Older
ReleasesLock == pc \in Done => lock # "older"
NeverMigratesNewerSchema == pc = "migrating" => stored <= Older /\ stored = seen

Settles == <>(pc \in Done)
=============================================================================
