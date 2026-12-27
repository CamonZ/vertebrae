---- MODULE PipelineCount ----
(* One pipeline step count. Events carry changes to add, not the new total, so
   a summary read must not overlap them. README.md maps the actions. *)
EXTENDS Naturals
CONSTANTS Changes, Attempts,
          Restart,  \* a reconnect replaces reads that began before the outage
          Ordered   \* events for changes inside an answer arrive before it
VARIABLES up, server, sent, loaded, count, read, snap, overlap, attempt
vars == <<up, server, sent, loaded, count, read, snap, overlap, attempt>>

Reading == read # "idle"

Init == /\ up = TRUE /\ server = 0 /\ sent = 0 /\ loaded = FALSE /\ count = 0
        /\ read = "asked" /\ snap = 0 /\ overlap = FALSE /\ attempt = 1

\* sent counts changes whose event was delivered or lost.
Mutate == /\ server < Changes /\ server' = server + 1
          /\ sent' = IF up THEN sent ELSE server + 1
          /\ UNCHANGED <<up, loaded, count, read, snap, overlap, attempt>>

Deliver == /\ up /\ sent < server /\ sent' = sent + 1
           /\ count' = IF loaded THEN count + 1 ELSE count
           /\ overlap' = Reading
           /\ UNCHANGED <<up, server, loaded, read, snap, attempt>>

Serve == /\ read = "asked" /\ read' = "served" /\ snap' = server
         /\ UNCHANGED <<up, server, sent, loaded, count, overlap, attempt>>

Answerable == read = "served" /\ (Ordered => sent >= snap)

Reply == /\ Answerable /\ (~overlap \/ attempt = Attempts)
         /\ count' = snap /\ loaded' = TRUE
         /\ read' = "idle" /\ snap' = 0 /\ overlap' = FALSE /\ attempt' = 1
         /\ UNCHANGED <<up, server, sent>>

Reread == /\ Answerable /\ overlap /\ attempt < Attempts
          /\ read' = "asked" /\ snap' = 0 /\ overlap' = FALSE /\ attempt' = attempt + 1
          /\ UNCHANGED <<up, server, sent, loaded, count>>

Disconnect == /\ up /\ up' = FALSE /\ sent' = server
              /\ UNCHANGED <<server, loaded, count, read, snap, overlap, attempt>>

Reconnect == /\ ~up /\ up' = TRUE
             /\ IF loaded \/ Restart
                THEN read' = "asked" /\ snap' = 0 /\ overlap' = FALSE /\ attempt' = 1
                ELSE UNCHANGED <<read, snap, overlap, attempt>>
             /\ UNCHANGED <<server, sent, loaded, count>>

Next == Mutate \/ Deliver \/ Serve \/ Reply \/ Reread \/ Disconnect \/ Reconnect

TypeOK == /\ server \in 0..Changes /\ sent \in 0..server /\ snap \in 0..server
          /\ attempt \in 1..Attempts
\* With nothing left in flight, the count matches the server.
Converged == (up /\ loaded /\ ~Reading /\ sent = server) => count = server
====
