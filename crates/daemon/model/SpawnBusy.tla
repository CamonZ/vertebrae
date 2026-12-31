---- MODULE SpawnBusy ----
\* Tests in one Linux process, each starting a core over and over. A forked child
\* holds every handle that was open at the fork until it execs. Exec fails with
\* ETXTBSY while any process has the launched file open for writing.

CONSTANTS
    Cores,
    \* Whether a core launches a copy its test wrote, instead of the built binary.
    Copies

VARIABLES
    phase,
    \* The cores whose copy this core's child holds open for writing.
    inherited

vars == <<phase, inherited>>

Phases == {"idle", "copying", "copied", "forked", "running", "busy"}

TypeOK ==
    /\ phase \in [Cores -> Phases]
    /\ inherited \in [Cores -> SUBSET Cores]

Init ==
    /\ phase = [c \in Cores |-> "idle"]
    /\ inherited = [c \in Cores |-> {}]

OpenCopy(c) ==
    /\ Copies
    /\ phase[c] = "idle"
    /\ phase' = [phase EXCEPT ![c] = "copying"]
    /\ UNCHANGED inherited

CloseCopy(c) ==
    /\ phase[c] = "copying"
    /\ phase' = [phase EXCEPT ![c] = "copied"]
    /\ UNCHANGED inherited

Fork(c) ==
    /\ phase[c] = IF Copies THEN "copied" ELSE "idle"
    /\ phase' = [phase EXCEPT ![c] = "forked"]
    /\ inherited' = [inherited EXCEPT ![c] = {d \in Cores : phase[d] = "copying"}]

\* Cargo closed the built binary before the tests started, so only copies have
\* writers.
OpenForWriting(c) == Copies /\ \E d \in Cores : c \in inherited[d]

Exec(c) ==
    /\ phase[c] = "forked"
    /\ phase' = [phase EXCEPT ![c] = IF OpenForWriting(c) THEN "busy" ELSE "running"]
    /\ inherited' = [inherited EXCEPT ![c] = {}]

Stop(c) ==
    /\ phase[c] = "running"
    /\ phase' = [phase EXCEPT ![c] = "idle"]
    /\ UNCHANGED inherited

Next ==
    \E c \in Cores : OpenCopy(c) \/ CloseCopy(c) \/ Fork(c) \/ Exec(c) \/ Stop(c)

Spec == Init /\ [][Next]_vars

NoLaunchIsBusy == \A c \in Cores : phase[c] /= "busy"

====
