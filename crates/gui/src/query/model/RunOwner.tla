---- MODULE RunOwner ----
(* One cached run list holding two runs. Events can be lost, repeated and late,
   and never say where a run was placed, so the list asks the server for it.
   README.md maps each action to the TypeScript that performs it. *)
EXTENDS Naturals
CONSTANTS Runs, Versions,
          AnyStatus,     \* every placed status asks, not only executing
          CarryOver,     \* writing to the list keeps a refetch it still owes
          RestartHidden, \* an unmounted list restarts a read already in flight
          AskOnce        \* only an event that changed the list asks
VARIABLES recorded, server, cache, mounted, read, snap, owed, failed, asks
vars == <<recorded, server, cache, mounted, read, snap, owed, failed, asks>>

\* Version 0 is queued, 1 executing and 2 waiting. Runs are placed by version 1.
Placed(v) == v >= 1
Max(x, y) == IF x > y THEN x ELSE y
None == [r \in Runs |-> 0]

\* Runs that are not recorded belong to a server that cannot name their owner.
Init == /\ recorded \in [Runs -> BOOLEAN]
        /\ server = None /\ cache = [r \in Runs |-> [v |-> 0, owned |-> FALSE]]
        /\ mounted = TRUE /\ read = "idle" /\ snap = None
        /\ owed = FALSE /\ failed = FALSE /\ asks = 0

Mutate(r) == /\ server[r] < Versions /\ server' = [server EXCEPT ![r] = @ + 1]
             /\ UNCHANGED <<recorded, cache, mounted, read, snap, owed, failed, asks>>

\* Any version so far, in any order and any number of times. Lost ones never come.
Deliver(r, v) ==
  /\ v <= server[r]
  /\ LET applied == v > cache[r].v
         row     == [cache[r] EXCEPT !.v = Max(@, v)]
         ask     == /\ Placed(row.v) /\ ~row.owned /\ (AnyStatus \/ row.v = 1)
                    /\ (applied \/ ~AskOnce)
         restart == ask /\ (mounted \/ (RestartHidden /\ read # "idle"))
     IN /\ cache' = [cache EXCEPT ![r] = row]
        /\ owed' = (ask \/ (owed /\ (CarryOver \/ ~applied)))
        /\ read' = IF restart THEN "asked" ELSE read
        /\ snap' = IF restart THEN None ELSE snap
        /\ failed' = (failed /\ ~restart)
        /\ asks' = IF ask THEN asks + 1 ELSE asks
  /\ UNCHANGED <<recorded, server, mounted>>

Serve == /\ read = "asked" /\ read' = "served" /\ snap' = server
         /\ UNCHANGED <<recorded, server, cache, mounted, owed, failed, asks>>

Reply == /\ read = "served" /\ read' = "idle" /\ snap' = None /\ owed' = FALSE
         /\ cache' = [r \in Runs |-> [v |-> Max(cache[r].v, snap[r]),
                       owned |-> cache[r].owned \/ (Placed(snap[r]) /\ recorded[r])]]
         /\ UNCHANGED <<recorded, server, mounted, failed, asks>>

Fail == /\ read # "idle" /\ read' = "idle" /\ snap' = None /\ owed' = TRUE /\ failed' = TRUE
        /\ UNCHANGED <<recorded, server, cache, mounted, asks>>

Hide == /\ mounted /\ mounted' = FALSE
        /\ UNCHANGED <<recorded, server, cache, read, snap, owed, failed, asks>>

Show == /\ ~mounted /\ mounted' = TRUE
        /\ LET start == owed /\ read = "idle"
           IN read' = (IF start THEN "asked" ELSE read) /\ failed' = (failed /\ ~start)
        /\ UNCHANGED <<recorded, server, cache, snap, owed, asks>>

Next == \/ \E r \in Runs : Mutate(r) \/ \E v \in 0..Versions : Deliver(r, v)
        \/ Serve \/ Reply \/ Fail \/ Hide \/ Show

TypeOK == /\ read \in {"idle", "asked", "served"}
          /\ \A r \in Runs : cache[r].v <= server[r] /\ snap[r] <= server[r]

Awaiting(r) == Placed(cache[r].v) /\ ~cache[r].owned /\ recorded[r]
\* A placed run without its owner always has a refetch coming.
Owed == \A r \in Runs : Awaiting(r) => owed
\* Once a visible list has nothing in flight, its owners match the server.
Resolved == (mounted /\ read = "idle" /\ ~failed) => \A r \in Runs : ~Awaiting(r)
\* Repeated events, and owners nobody recorded, cannot ask forever.
RECURSIVE Total(_)
Total(S) == IF S = {} THEN 0 ELSE LET r == CHOOSE x \in S : TRUE IN cache[r].v + Total(S \ {r})
Bounded == asks <= Total(Runs)
====
