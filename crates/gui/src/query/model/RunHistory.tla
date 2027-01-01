---- MODULE RunHistory ----
(* One cached run tree, read one run per page from the newest to the oldest.
   Runs are created and change while a read is under way. Events only say that
   something changed. README.md maps each action to the TypeScript that performs it. *)
EXTENDS Naturals
CONSTANTS Runs, Versions,
          Restart, \* a change restarts a read already under way
          Recover, \* a reconnect reads again
          Atomic   \* pages are shown together, not as each arrives
VARIABLES server, cache, pending, connected, mounted, read, next, page, got, owed, failed
vars == <<server, cache, pending, connected, mounted, read, next, page, got, owed, failed>>

Rows == 1..Runs
None == [r \in Rows |-> 0]
\* Version 0 is a run that does not exist yet. Runs are created in order.
Count(rows) == IF \E r \in Rows : rows[r] > 0
               THEN CHOOSE r \in Rows : rows[r] > 0 /\ \A s \in Rows : s > r => rows[s] = 0
               ELSE 0

\* next = 0 asks for the newest page; n > 0 for the page that ends at run n.
Init == /\ server = [r \in Rows |-> IF r = 1 THEN 1 ELSE 0] /\ cache = None
        /\ pending = {} /\ connected = TRUE /\ mounted = TRUE
        /\ read = "asked" /\ next = 0 /\ page = 0 /\ got = None /\ owed = TRUE /\ failed = FALSE

\* Begin(now): a whole read starts from the newest page, or is owed while hidden.
Begin(now) == /\ owed' = TRUE
              /\ IF now THEN read' = "asked" /\ next' = 0 /\ page' = 0 /\ got' = None /\ failed' = FALSE
                 ELSE UNCHANGED <<read, next, page, got, failed>>

Mutate(r) == /\ server[r] < Versions /\ (IF r = 1 THEN TRUE ELSE server[r - 1] > 0)
             /\ server' = [server EXCEPT ![r] = @ + 1]
             /\ pending' = IF connected THEN pending \cup {r} ELSE pending
             /\ UNCHANGED <<cache, connected, mounted, read, next, page, got, owed, failed>>

\* Any run's event, in any order and any number of times.
Deliver(r) == /\ connected /\ server[r] > 0 /\ pending' = pending \ {r}
              /\ Begin(mounted /\ (Restart \/ read = "idle"))
              /\ UNCHANGED <<server, cache, connected, mounted>>

Disconnect == /\ connected /\ connected' = FALSE /\ pending' = {}
              /\ UNCHANGED <<server, cache, mounted, read, next, page, got, owed, failed>>

Reconnect == /\ ~connected /\ connected' = TRUE
             /\ IF Recover THEN Begin(mounted)
                ELSE UNCHANGED <<read, next, page, got, owed, failed>>
             /\ UNCHANGED <<server, cache, pending, mounted>>

\* page is the run served, which got holds until the last page arrives.
Serve == /\ read = "asked" /\ read' = "served"
         /\ LET r == IF next = 0 THEN Count(server) ELSE next
            IN page' = r /\ got' = [got EXCEPT ![r] = server[r]]
         /\ UNCHANGED <<server, cache, pending, connected, mounted, next, owed, failed>>

Reply == /\ read = "served" /\ page' = 0
         /\ IF page > 1
            THEN /\ read' = "asked" /\ next' = page - 1 /\ UNCHANGED <<got, owed>>
                 /\ cache' = IF Atomic THEN cache
                             ELSE [r \in Rows |-> IF got[r] > 0 THEN got[r] ELSE cache[r]]
            ELSE read' = "idle" /\ next' = 0 /\ got' = None /\ owed' = FALSE /\ cache' = got
         /\ UNCHANGED <<server, pending, connected, mounted, failed>>

Fail == /\ read # "idle" /\ read' = "idle" /\ next' = 0 /\ page' = 0 /\ got' = None
        /\ owed' = TRUE /\ failed' = TRUE
        /\ UNCHANGED <<server, cache, pending, connected, mounted>>

\* Hiding the view abandons its read, which is then still owed.
Hide == /\ mounted /\ mounted' = FALSE
        /\ read' = "idle" /\ next' = 0 /\ page' = 0 /\ got' = None
        /\ UNCHANGED <<server, cache, pending, connected, owed, failed>>

Show == /\ ~mounted /\ mounted' = TRUE
        /\ IF owed THEN Begin(TRUE) ELSE UNCHANGED <<read, next, page, got, owed, failed>>
        /\ UNCHANGED <<server, cache, pending, connected>>

Next == \/ \E r \in Rows : Mutate(r) \/ Deliver(r)
        \/ Disconnect \/ Reconnect \/ Serve \/ Reply \/ Fail \/ Hide \/ Show

TypeOK == /\ read \in {"idle", "asked", "served"} /\ page \in 0..Runs /\ next \in 0..Runs
          /\ \A r \in Rows : cache[r] <= server[r] /\ got[r] <= server[r]
\* A cached tree never lacks a run older than one it shows.
Whole == \A r \in Rows : (IF r > 1 THEN cache[r] > 0 => cache[r - 1] > 0 ELSE TRUE)
\* A visible tree with nothing in flight or on its way matches the server.
Converged == (connected /\ mounted /\ pending = {} /\ read = "idle" /\ ~failed) => cache = server
====
