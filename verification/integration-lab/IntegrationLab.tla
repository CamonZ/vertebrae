---- MODULE IntegrationLab ----
\* Commands of scripts/integration-lab.py on one checkout's lab. A command can
\* fail or be killed at any point, and a second one can start at any time.
EXTENDS Naturals

CONSTANTS
    Commands,
    Resources,
    \* How many labs are started. Each has its own generation of credentials.
    Labs,
    \* The guard that is turned off, or "none".
    Broken

VARIABLES
    phase,
    \* What Docker holds for the lab, as <<resource, generation>>.
    held,
    \* What a command remembers creating. Dies with it.
    made,
    \* The generation named by lab.json, or 0 without the file.
    marker,
    generation,
    \* How the last command ended.
    last,
    \* Whether the installed services are untouched.
    installed

vars == <<phase, held, made, marker, generation, last, installed>>

Phases == {"idle", "replacing", "creating", "undoing", "removing", "watching"}
Removing == {"replacing", "undoing", "removing"}

TypeOK ==
    /\ phase \in [Commands -> Phases]
    /\ held \subseteq Resources \X (1..Labs)
    /\ made \in [Commands -> SUBSET (Resources \X (1..Labs))]
    /\ marker \in 0..Labs
    /\ generation \in 0..Labs
    /\ last \in {"none", "ready", "removed", "failed"}
    /\ installed \in BOOLEAN

Init ==
    /\ phase = [c \in Commands |-> "idle"]
    /\ held = {}
    /\ made = [c \in Commands |-> {}]
    /\ marker = 0
    /\ generation = 0
    /\ last = "none"
    /\ installed = TRUE

Free == Broken = "lock" \/ \A c \in Commands : phase[c] = "idle"

Go(c, to) == phase' = [phase EXCEPT ![c] = to]

\* Removal takes the marker first, so a killed removal never leaves a lab that
\* other commands would use.
Unmark(to) == marker' = IF to \in Removing /\ Broken /= "marker" THEN 0 ELSE marker

Start(c, to) ==
    /\ phase[c] = "idle"
    /\ Free
    /\ Go(c, to)
    /\ Unmark(to)
    /\ last' = "none"
    /\ UNCHANGED <<held, made, generation, installed>>

Up(c) == Start(c, "replacing")
Down(c) == Start(c, "removing")
Gui(c) == marker /= 0 /\ Start(c, "watching")

\* Docker's labels name the lab's resources, whoever created them.
Removable(c) == IF Broken = "tracked" THEN held \cap made[c] ELSE held

RemoveOne(c) ==
    /\ phase[c] \in Removing
    /\ \E r \in Removable(c) : held' = held \ {r}
    /\ installed' = (installed /\ Broken /= "unscoped")
    /\ UNCHANGED <<phase, made, marker, generation, last>>

Removed(c) ==
    /\ phase[c] \in Removing
    /\ Removable(c) = {}
    /\ marker' = 0
    /\ made' = [made EXCEPT ![c] = {}]
    /\ IF phase[c] = "replacing"
       THEN /\ generation < Labs
            /\ generation' = generation + 1
            /\ Go(c, "creating")
            /\ last' = last
       ELSE /\ generation' = generation
            /\ Go(c, "idle")
            /\ last' = IF phase[c] = "undoing" THEN "failed" ELSE "removed"
    /\ UNCHANGED <<held, installed>>

Create(c) ==
    /\ phase[c] = "creating"
    /\ \E r \in Resources :
        /\ <<r, generation>> \notin made[c]
        /\ held' = held \cup {<<r, generation>>}
        /\ made' = [made EXCEPT ![c] = @ \cup {<<r, generation>>}]
    /\ UNCHANGED <<phase, marker, generation, last, installed>>

Finish(c) ==
    /\ phase[c] = "creating"
    /\ {m[1] : m \in made[c]} = Resources
    /\ marker' = generation
    /\ last' = "ready"
    /\ Go(c, "idle")
    /\ UNCHANGED <<held, made, generation, installed>>

Fail(c) ==
    /\ phase[c] = "creating"
    /\ Go(c, "undoing")
    /\ Unmark("undoing")
    /\ UNCHANGED <<held, made, generation, last, installed>>

Quit(c) ==
    /\ phase[c] = "watching"
    /\ Go(c, "idle")
    /\ UNCHANGED <<held, made, marker, generation, last, installed>>

\* The system releases the lock. Nothing else is cleaned up.
Killed(c) ==
    /\ phase[c] /= "idle"
    /\ Go(c, "idle")
    /\ made' = [made EXCEPT ![c] = {}]
    /\ UNCHANGED <<held, marker, generation, last, installed>>

Next == \E c \in Commands :
    \/ Up(c) \/ Down(c) \/ Gui(c)
    \/ RemoveOne(c) \/ Removed(c) \/ Create(c) \/ Finish(c) \/ Fail(c)
    \/ Quit(c) \/ Killed(c)

Spec == Init /\ [][Next]_vars

\* A lab that commands can use is whole and has one generation of credentials.
ReadyIsWhole == marker /= 0 => held = Resources \X {marker}

\* A command that reported a failed start or a removal left nothing behind.
EndsClean == last \in {"failed", "removed"} => held = {}

ObserverHasLab == (\E c \in Commands : phase[c] = "watching") => marker /= 0

InstalledUntouched == installed

====
