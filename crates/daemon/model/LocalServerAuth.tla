------------------------- MODULE LocalServerAuth -------------------------
\* Formal model of local-server connection, per-boot bearer authentication,
\* origin/CSRF enforcement, WebSocket topic multiplexing, and clean shutdown.
\*
\* Maps 1-to-1 to:
\*   - crates/daemon/src/local_server/auth_state.rs (LocalServerAuthMachine)
\*   - crates/daemon/src/local_server/auth.rs       (AuthConfig, validate_origin, verify_bearer)
\*   - crates/daemon/src/local_server/server.rs     (HTTP/WS connection lifecycle)
\*
\* Run with:
\*   everystate -config LocalServerAuth.cfg LocalServerAuth.tla

EXTENDS FiniteSets, Naturals

CONSTANTS
    Conns,                    \* Set of candidate connections, e.g. {"c1", "c2"}
    Topics,                   \* Set of WS subscription topics, e.g. {"chat", "realtime"}
    MaxEpochs,                \* Max server boot epochs to explore, e.g. 2
    RequireBearerAuth,        \* TRUE in production: require current-epoch bearer token
    RequireOriginCheck,       \* TRUE in production: reject disallowed browser Origin headers
    ClearConnsOnShutdown      \* TRUE in production: drop all connections & subscriptions on shutdown

VARIABLES
    serverState,              \* "Stopped" | "Running"
    sessionEpoch,             \* 0..MaxEpochs (incremented on every server start)
    connState,                \* [c \in Conns |-> "Closed" | "OpenUnauth" | "Authenticated" | "Rejected"]
    connEpoch,                \* [c \in Conns |-> 0..MaxEpochs]
    originAllowed,            \* [c \in Conns |-> BOOLEAN]
    subscriptions,            \* [c \in Conns |-> SUBSET Topics]
    servedUnauth,             \* BOOLEAN: ghost latch if protected data was served without valid auth+origin+epoch
    wsAfterShutdown           \* BOOLEAN: ghost latch if a frame was delivered after server shutdown

vars == <<serverState, sessionEpoch, connState, connEpoch, originAllowed, subscriptions, servedUnauth, wsAfterShutdown>>

ConnStates == {"Closed", "OpenUnauth", "Authenticated", "Rejected"}

TypeOK ==
    /\ serverState \in {"Stopped", "Running"}
    /\ sessionEpoch \in 0..MaxEpochs
    /\ connState \in [Conns -> ConnStates]
    /\ connEpoch \in [Conns -> 0..MaxEpochs]
    /\ originAllowed \in [Conns -> BOOLEAN]
    /\ subscriptions \in [Conns -> SUBSET Topics]
    /\ servedUnauth \in BOOLEAN
    /\ wsAfterShutdown \in BOOLEAN

Init ==
    /\ serverState = "Stopped"
    /\ sessionEpoch = 0
    /\ connState = [c \in Conns |-> "Closed"]
    /\ connEpoch = [c \in Conns |-> 0]
    /\ originAllowed = [c \in Conns |-> FALSE]
    /\ subscriptions = [c \in Conns |-> {}]
    /\ servedUnauth = FALSE
    /\ wsAfterShutdown = FALSE

\* Start local-server on a fresh boot epoch with a new random bearer token.
StartServer ==
    /\ serverState = "Stopped"
    /\ sessionEpoch < MaxEpochs
    /\ serverState' = "Running"
    /\ sessionEpoch' = sessionEpoch + 1
    /\ connState' = [c \in Conns |-> "Closed"]
    /\ connEpoch' = [c \in Conns |-> 0]
    /\ originAllowed' = [c \in Conns |-> FALSE]
    /\ subscriptions' = [c \in Conns |-> {}]
    /\ UNCHANGED <<servedUnauth, wsAfterShutdown>>

\* Accept a local TCP connection (HTTP or WS upgrade) with Origin already inspected.
OpenConnection(c, allowed) ==
    /\ serverState = "Running"
    /\ connState[c] = "Closed"
    /\ IF allowed \/ ~RequireOriginCheck
       THEN /\ connState' = [connState EXCEPT ![c] = "OpenUnauth"]
            /\ originAllowed' = [originAllowed EXCEPT ![c] = allowed]
       ELSE /\ connState' = [connState EXCEPT ![c] = "Rejected"]
            /\ originAllowed' = [originAllowed EXCEPT ![c] = FALSE]
    /\ connEpoch' = [connEpoch EXCEPT ![c] = 0]
    /\ subscriptions' = [subscriptions EXCEPT ![c] = {}]
    /\ UNCHANGED <<serverState, sessionEpoch, servedUnauth, wsAfterShutdown>>

\* Attempt to authenticate connection c with a token from `epoch`.
Authenticate(c, epoch) ==
    /\ serverState = "Running"
    /\ connState[c] = "OpenUnauth"
    /\ epoch \in 0..MaxEpochs
    /\ epoch <= sessionEpoch
    /\ IF (~RequireBearerAuth \/ epoch = sessionEpoch) /\ (~RequireOriginCheck \/ originAllowed[c])
       THEN /\ connState' = [connState EXCEPT ![c] = "Authenticated"]
            /\ connEpoch' = [connEpoch EXCEPT ![c] = epoch]
       ELSE /\ connState' = [connState EXCEPT ![c] = "Rejected"]
            /\ connEpoch' = [connEpoch EXCEPT ![c] = 0]
    /\ UNCHANGED <<serverState, sessionEpoch, originAllowed, subscriptions, servedUnauth, wsAfterShutdown>>

\* Subscribe connection c to a multiplexed WS topic.
Subscribe(c, t) ==
    /\ serverState = "Running"
    /\ connState[c] = "Authenticated"
    /\ t \notin subscriptions[c]
    /\ subscriptions' = [subscriptions EXCEPT ![c] = subscriptions[c] \cup {t}]
    /\ servedUnauth' = (servedUnauth \/ ~originAllowed[c] \/ connEpoch[c] # sessionEpoch)
    /\ UNCHANGED <<serverState, sessionEpoch, connState, connEpoch, originAllowed, wsAfterShutdown>>

\* Unsubscribe connection c from a multiplexed WS topic.
Unsubscribe(c, t) ==
    /\ connState[c] = "Authenticated"
    /\ t \in subscriptions[c]
    /\ subscriptions' = [subscriptions EXCEPT ![c] = subscriptions[c] \ {t}]
    /\ UNCHANGED <<serverState, sessionEpoch, connState, connEpoch, originAllowed, servedUnauth, wsAfterShutdown>>

\* Serve a protected HTTP RPC or deliver a WS event on topic t to connection c.
ServeRequest(c) ==
    /\ connState[c] = "Authenticated"
    /\ IF serverState = "Stopped"
       THEN wsAfterShutdown' = TRUE
       ELSE UNCHANGED wsAfterShutdown
    /\ servedUnauth' = (servedUnauth \/ ~originAllowed[c] \/ connEpoch[c] # sessionEpoch)
    /\ UNCHANGED <<serverState, sessionEpoch, connState, connEpoch, originAllowed, subscriptions>>

\* Close a connection cleanly (or reset a Rejected connection slot for reuse).
CloseConnection(c) ==
    /\ connState[c] \in {"OpenUnauth", "Authenticated", "Rejected"}
    /\ connState' = [connState EXCEPT ![c] = "Closed"]
    /\ connEpoch' = [connEpoch EXCEPT ![c] = 0]
    /\ originAllowed' = [originAllowed EXCEPT ![c] = FALSE]
    /\ subscriptions' = [subscriptions EXCEPT ![c] = {}]
    /\ UNCHANGED <<serverState, sessionEpoch, servedUnauth, wsAfterShutdown>>

\* Gracefully shut down local-server and tear down all active connections.
ShutdownServer ==
    /\ serverState = "Running"
    /\ serverState' = "Stopped"
    /\ IF ClearConnsOnShutdown
       THEN /\ connState' = [c \in Conns |-> "Closed"]
            /\ connEpoch' = [c \in Conns |-> 0]
            /\ originAllowed' = [c \in Conns |-> FALSE]
            /\ subscriptions' = [c \in Conns |-> {}]
       ELSE UNCHANGED <<connState, connEpoch, originAllowed, subscriptions>>
    /\ UNCHANGED <<sessionEpoch, servedUnauth, wsAfterShutdown>>

Next ==
    \/ StartServer
    \/ ShutdownServer
    \/ \E c \in Conns :
        \/ \E allowed \in BOOLEAN : OpenConnection(c, allowed)
        \/ \E epoch \in 0..MaxEpochs : Authenticate(c, epoch)
        \/ \E t \in Topics : Subscribe(c, t)
        \/ \E t \in Topics : Unsubscribe(c, t)
        \/ ServeRequest(c)
        \/ CloseConnection(c)

Spec == Init /\ [][Next]_vars

\* --- Safety Invariants ---

\* No protected request or subscription may be served without a valid current-epoch bearer token.
NoUnauthAccess ==
    /\ ~servedUnauth
    /\ \A c \in Conns :
        connState[c] = "Authenticated" => connEpoch[c] = sessionEpoch

\* No cross-origin browser request may ever become authenticated or hold subscriptions.
NoCrossOriginAccess ==
    \A c \in Conns :
        /\ connState[c] = "Authenticated" => originAllowed[c]
        /\ subscriptions[c] # {} => connState[c] = "Authenticated"

\* After server shutdown, no connection remains authenticated and no frame may be delivered.
NoDeliveryAfterShutdown ==
    /\ ~wsAfterShutdown
    /\ serverState = "Stopped" =>
        \A c \in Conns : connState[c] \in {"Closed", "Rejected"} /\ subscriptions[c] = {}

=============================================================================
