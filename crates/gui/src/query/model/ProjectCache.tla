---- MODULE ProjectCache ----
(* Two projects sharing one account connection, one versioned row per project.
   README.md maps each action to the TypeScript that performs it. *)
EXTENDS Naturals, Sequences
CONSTANTS Projects, Versions, Replacements,
          Seeds,    \* an event creates the entry while its first read is pending
          Merge,    \* a reply keeps the events that arrived during its read
          Restart,  \* a reconnect replaces reads that began before the outage
          Retire,   \* the reply to a replaced read is ignored
          Scoped    \* a reply is stored under the project that asked for it
VARIABLES selected, up, server, queue, cache, read, snap, seen, late, known, replaced
vars == <<selected, up, server, queue, cache, read, snap, seen, late, known, replaced>>

Max(x, y) == IF x > y THEN x ELSE y
Row(p, v) == [by |-> p, v |-> v]
Unloaded == [by |-> "", v |-> 0]
Loaded(p) == cache[p].v > 0
Reading(p) == read[p] # "idle"

\* What a replaced read will eventually answer. Zero when there is none.
Abandoned(p) == IF read[p] = "served" THEN snap[p]
                ELSE IF read[p] = "asked" THEN server[p] ELSE late[p]

Init == /\ selected \in Projects /\ up = TRUE /\ replaced = 0
        /\ server = [p \in Projects |-> 1]
        /\ queue = [p \in Projects |-> <<>>]
        /\ cache = [p \in Projects |-> Unloaded]
        /\ read = [p \in Projects |-> IF p = selected THEN "asked" ELSE "idle"]
        /\ snap = [p \in Projects |-> 0] /\ seen = [p \in Projects |-> 0]
        /\ late = [p \in Projects |-> 0] /\ known = [p \in Projects |-> 0]

Select(p) == /\ p # selected /\ selected' = p
             /\ read' = [read EXCEPT ![p] = IF Loaded(p) \/ Reading(p) THEN @ ELSE "asked"]
             /\ UNCHANGED <<up, server, queue, cache, snap, seen, late, known, replaced>>

Mutate(p) == /\ server[p] < Versions
             /\ server' = [server EXCEPT ![p] = @ + 1]
             /\ queue' = [queue EXCEPT ![p] = IF up THEN Append(@, server[p] + 1) ELSE @]
             /\ UNCHANGED <<selected, up, cache, read, snap, seen, late, known, replaced>>

Deliver(p) ==
  /\ queue[p] # <<>>
  /\ LET v == Head(queue[p]) IN
     /\ queue' = [queue EXCEPT ![p] = Tail(@)]
     /\ cache' = [cache EXCEPT ![p] =
          IF Loaded(p) THEN Row(p, Max(@.v, v))
          ELSE IF Seeds /\ Reading(p) THEN Row(p, v) ELSE @]
     /\ seen' = [seen EXCEPT ![p] = IF Reading(p) THEN v ELSE @]
     /\ known' = [known EXCEPT ![p] = Max(@, v)]
  /\ UNCHANGED <<selected, up, server, read, snap, late, replaced>>

Serve(p) == /\ read[p] = "asked"
            /\ read' = [read EXCEPT ![p] = "served"]
            /\ snap' = [snap EXCEPT ![p] = server[p]]
            /\ UNCHANGED <<selected, up, server, queue, cache, seen, late, known, replaced>>

Finish(p, state) == /\ read' = [read EXCEPT ![p] = state]
                    /\ snap' = [snap EXCEPT ![p] = 0]
                    /\ seen' = [seen EXCEPT ![p] = 0]

\* A surface without row versions keeps the last event even when the answer is
\* newer. The event for that newer change is still queued, or a reconnect rereads.
Installable(p) == IF ~Merge THEN {snap[p]}
                  ELSE {Max(snap[p], seen[p])} \cup (IF seen[p] > 0 THEN {seen[p]} ELSE {})

Reply(p) ==
  /\ read[p] = "served"
  /\ \E v \in Installable(p) :
     /\ cache' = [cache EXCEPT ![IF Scoped THEN p ELSE selected] = Row(p, v)]
     /\ known' = [known EXCEPT ![p] = Max(@, v)]
  /\ Finish(p, "idle")
  /\ UNCHANGED <<selected, up, server, queue, late, replaced>>

\* An overtaken reply may be discarded and asked for again instead of merged.
Reread(p) == /\ read[p] = "served" /\ seen[p] > 0 /\ Finish(p, "asked")
             /\ UNCHANGED <<selected, up, server, queue, cache, late, known, replaced>>

Late(p) == /\ late[p] > 0
           /\ late' = [late EXCEPT ![p] = 0]
           /\ cache' = [cache EXCEPT ![p] = IF Retire THEN @ ELSE Row(p, late[p])]
           /\ UNCHANGED <<selected, up, server, queue, read, snap, seen, known, replaced>>

\* Events not delivered before the socket drops are lost.
Disconnect == /\ up /\ up' = FALSE
              /\ queue' = [p \in Projects |-> <<>>]
              /\ UNCHANGED <<selected, server, cache, read, snap, seen, late, known, replaced>>

Renewed(p) == Loaded(p) \/ (Reading(p) /\ Restart)
Reconnect == /\ ~up /\ up' = TRUE
             /\ read' = [p \in Projects |-> IF Renewed(p) THEN "asked" ELSE read[p]]
             /\ snap' = [p \in Projects |-> IF Renewed(p) THEN 0 ELSE snap[p]]
             /\ seen' = [p \in Projects |-> IF Renewed(p) THEN 0 ELSE seen[p]]
             /\ late' = [p \in Projects |-> IF Renewed(p) THEN Abandoned(p) ELSE late[p]]
             /\ UNCHANGED <<selected, server, queue, cache, known, replaced>>

\* Replacing the account connection retires every project's data and reads.
Replace(p) == /\ replaced < Replacements /\ replaced' = replaced + 1
              /\ selected' = p /\ up' = TRUE
              /\ queue' = [q \in Projects |-> <<>>]
              /\ cache' = [q \in Projects |-> Unloaded]
              /\ late' = [q \in Projects |-> Abandoned(q)]
              /\ read' = [q \in Projects |-> IF q = p THEN "asked" ELSE "idle"]
              /\ snap' = [q \in Projects |-> 0] /\ seen' = [q \in Projects |-> 0]
              /\ known' = [q \in Projects |-> 0]
              /\ UNCHANGED server

Next == \/ Disconnect \/ Reconnect
        \/ \E p \in Projects : \/ Select(p) \/ Mutate(p) \/ Deliver(p) \/ Serve(p)
                               \/ Reply(p) \/ Reread(p) \/ Late(p) \/ Replace(p)

TypeOK == /\ selected \in Projects /\ up \in BOOLEAN /\ replaced \in 0..Replacements
          /\ \A p \in Projects : /\ server[p] \in 1..Versions
                                 /\ read[p] \in {"idle", "asked", "served"}
                                 /\ cache[p].v \in 0..Versions
Isolated == \A p \in Projects : Loaded(p) => cache[p].by = p
\* No row falls behind a version its project has already shown or been sent.
Fresh == \A p \in Projects : Loaded(p) => cache[p].v >= known[p]
\* With nothing left in flight, every loaded row matches the server.
Converged == \A p \in Projects :
  (up /\ Loaded(p) /\ ~Reading(p) /\ queue[p] = <<>>) => cache[p].v = server[p]
====
