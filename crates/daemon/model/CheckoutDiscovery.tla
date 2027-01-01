---- MODULE CheckoutDiscovery ----
\* One project whose checkouts a daemon looks for under a root, while the user
\* decides about it, clones come and go, and the connection is replaced.
EXTENDS Naturals

CONSTANTS
    Clones,
    MaxConnections,
    \* Whether the user's decisions are read when the result of a scan is saved,
    \* or when the scan started.
    DecideLate,
    \* Whether a result for other roots than the current ones is dropped.
    CheckRoots,
    \* Whether a project with several checkouts is left alone.
    RequireUnique,
    \* Whether a snapshot keeps the generation its scan started under.
    KeepGeneration

None == 0

VARIABLES
    \* Checkouts of the project under the root.
    disk,
    rooted,
    \* What the user registered, and whether they removed the project instead.
    registered,
    excluded,
    \* What was discovered, and the checkouts it was chosen from.
    discovered,
    chosenFrom,
    \* The generation Sacrum expects, one for each connection.
    generation,
    \* The scan under way.
    scan,
    \* The generations of the last snapshot Sacrum took: when it was taken and
    \* when the scan behind it started.
    taken

vars == <<disk, rooted, registered, excluded, discovered, chosenFrom, generation, scan, taken>>

ASSUME Clones \subseteq (Nat \ {None})

Idle == [step |-> "idle", found |-> {}, rooted |-> FALSE, free |-> FALSE, generation |-> 0]

Free == registered = None /\ ~excluded

TypeOK ==
    /\ disk \subseteq Clones
    /\ rooted \in BOOLEAN
    /\ registered \in Clones \cup {None}
    /\ excluded \in BOOLEAN
    /\ discovered \in Clones \cup {None}
    /\ chosenFrom \subseteq Clones
    /\ generation \in 1..MaxConnections
    /\ scan.step \in {"idle", "scanned", "saved"}
    /\ taken \in [now : 0..MaxConnections, scan : 0..MaxConnections]

Init ==
    /\ disk \in SUBSET Clones
    /\ rooted = FALSE
    /\ registered = None
    /\ excluded = FALSE
    /\ discovered = None
    /\ chosenFrom = {}
    /\ generation = 1
    /\ scan = Idle
    /\ taken = [now |-> 0, scan |-> 0]

Forget == discovered' = None /\ chosenFrom' = {}

Register(clone) ==
    /\ registered' = clone
    /\ excluded' = FALSE
    /\ Forget
    /\ UNCHANGED <<disk, rooted, generation, scan, taken>>

Remove ==
    /\ registered # None \/ discovered # None
    /\ registered' = None
    /\ excluded' = TRUE
    /\ Forget
    /\ UNCHANGED <<disk, rooted, generation, scan, taken>>

AddRoot ==
    /\ ~rooted
    /\ rooted' = TRUE
    /\ UNCHANGED <<disk, registered, excluded, discovered, chosenFrom, generation, scan, taken>>

RemoveRoot ==
    /\ rooted
    /\ rooted' = FALSE
    /\ Forget
    /\ UNCHANGED <<disk, registered, excluded, generation, scan, taken>>

\* A moved checkout is one that goes and another that comes.
ChangeDisk ==
    /\ disk' \in SUBSET Clones
    /\ UNCHANGED <<rooted, registered, excluded, discovered, chosenFrom, generation, scan, taken>>

Scan ==
    /\ scan.step = "idle"
    /\ scan' = [step |-> "scanned", found |-> IF rooted THEN disk ELSE {}, rooted |-> rooted,
                free |-> Free, generation |-> generation]
    /\ UNCHANGED <<disk, rooted, registered, excluded, discovered, chosenFrom, generation, taken>>

Choices ==
    IF (IF DecideLate THEN Free ELSE scan.free)
       /\ scan.found # {}
       /\ (RequireUnique => \E only \in scan.found : scan.found = {only})
    THEN scan.found
    ELSE {None}

Save ==
    /\ scan.step = "scanned"
    /\ IF CheckRoots /\ scan.rooted # rooted
       THEN scan' = Idle /\ UNCHANGED <<discovered, chosenFrom>>
       ELSE /\ discovered' \in Choices
            /\ chosenFrom' = scan.found
            /\ scan' = [scan EXCEPT !.step = "saved"]
    /\ UNCHANGED <<disk, rooted, registered, excluded, generation, taken>>

\* Sacrum drops a snapshot of an earlier generation.
Advertise ==
    /\ scan.step = "saved"
    /\ taken' = IF KeepGeneration /\ scan.generation # generation
                THEN taken
                ELSE [now |-> generation, scan |-> scan.generation]
    /\ scan' = Idle
    /\ UNCHANGED <<disk, rooted, registered, excluded, discovered, chosenFrom, generation>>

Reconnect ==
    /\ generation < MaxConnections
    /\ generation' = generation + 1
    /\ UNCHANGED <<disk, rooted, registered, excluded, discovered, chosenFrom, scan, taken>>

Next ==
    \/ \E clone \in Clones : Register(clone)
    \/ Remove
    \/ AddRoot
    \/ RemoveRoot
    \/ ChangeDisk
    \/ Scan
    \/ Save
    \/ Advertise
    \/ Reconnect

Spec == Init /\ [][Next]_vars

UserDecides == discovered # None => Free

OnlyUnderRoots == discovered # None => rooted

OnlyUniqueMatches == discovered # None => chosenFrom = {discovered}

OnlyFreshSnapshots == taken.now = taken.scan

====
