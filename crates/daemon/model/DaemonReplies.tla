---- MODULE DaemonReplies ----
\* Which replies a daemon acts on while it loses its connection and joins again.
\* A reply can arrive late, more than once, or for another daemon.
EXTENDS Naturals

CONSTANTS
    Self,
    Daemons,
    None,
    MaxConnections,
    \* Messages sent on one connection, the join included.
    MaxSent,
    \* Whether a reply must be for the authenticated daemon.
    CheckDaemon,
    \* Whether replies are ignored while there is no connection.
    CheckPhase,
    \* Whether a reference is never used again, or only not on its connection.
    UniqueRefs

VARIABLES
    phase,
    connection,
    \* Messages sent on this connection, and on the ones before it.
    count,
    before,
    requests,
    \* The request whose reply the daemon waits for.
    pending,
    \* The reply acted on last, and what the daemon was doing.
    acted

vars == <<phase, connection, count, before, requests, pending, acted>>

Phases == {"joining", "connected", "reconnecting"}

Request(c, n, earlier) ==
    [connection |-> c, number |-> n, ref |-> IF UniqueRefs THEN earlier + n ELSE n]

TypeOK ==
    /\ phase \in Phases
    /\ connection \in 1..MaxConnections
    /\ count \in 1..MaxSent
    /\ before \in 0..(MaxConnections * MaxSent)
    /\ pending \in requests \cup {None}

Init ==
    /\ phase = "joining"
    /\ connection = 1
    /\ count = 1
    /\ before = 0
    /\ requests = {Request(1, 1, 0)}
    /\ pending = Request(1, 1, 0)
    /\ acted = None

\* What the daemon waited for stays until the next join replaces it.
Lose ==
    /\ phase /= "reconnecting"
    /\ phase' = "reconnecting"
    /\ UNCHANGED <<connection, count, before, requests, pending, acted>>

\* A new connection can also replace one that is still open.
Join ==
    /\ connection < MaxConnections
    /\ LET join == Request(connection + 1, 1, before + count)
       IN
           /\ requests' = requests \cup {join}
           /\ pending' = join
    /\ phase' = "joining"
    /\ connection' = connection + 1
    /\ before' = before + count
    /\ count' = 1
    /\ UNCHANGED acted

\* A later request takes the place of one without an answer.
Ask ==
    /\ phase = "connected"
    /\ count < MaxSent
    /\ LET request == Request(connection, count + 1, before)
       IN
           /\ requests' = requests \cup {request}
           /\ pending' = request
    /\ count' = count + 1
    /\ UNCHANGED <<phase, connection, before, acted>>

Receive(request, daemon) ==
    /\ pending /= None
    /\ request.ref = pending.ref
    /\ CheckDaemon => daemon = Self
    /\ CheckPhase => phase /= "reconnecting"
    /\ acted' = [daemon |-> daemon, request |-> request, awaited |-> pending, phase |-> phase]
    /\ pending' = None
    /\ phase' = IF phase = "joining" THEN "connected" ELSE phase
    /\ UNCHANGED <<connection, count, before, requests>>

Next ==
    \/ Lose
    \/ Join
    \/ Ask
    \/ \E request \in requests, daemon \in Daemons : Receive(request, daemon)

Spec == Init /\ [][Next]_vars

OnlyForThisDaemon == acted /= None => acted.daemon = Self

OnlyWhileConnected == acted /= None => acted.phase /= "reconnecting"

OnlyTheAwaitedRequest == acted /= None => acted.request = acted.awaited

====
