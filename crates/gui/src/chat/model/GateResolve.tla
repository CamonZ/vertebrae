---- MODULE GateResolve ----
(* Resolve, closure and replacement of the chat that answers one human input gate.
   A chat is a GUI session. A backend is one agent run inside it, so a chat that is
   resumed after its session ended keeps its identity and gets a new backend. *)
EXTENDS Naturals, FiniteSets

CONSTANTS
    Callers,      \* concurrent Resolve calls
    Chats,        \* chat ids are 1..Chats, in creation order
    Backends,     \* backend ids are 1..Backends, in launch order
    JoinPending,  \* a chat waiting for its kickoff is reused, never replaced
    FenceEvents   \* events reach a chat only through the backend it owns

VARIABLES
    chat,      \* "none", "waiting" for its kickoff, "live" or "ended"
    owner,     \* the backend a chat owns, or 0
    gates,     \* the chats bound to the gate
    call,      \* what each Resolve call is doing
    launched,  \* how many backends have started
    origin,    \* the chat each backend was started for, or 0
    heard      \* the backends whose text each chat shows

vars == <<chat, owner, gates, call, launched, origin, heard>>

ChatIds == 1..Chats
BackendIds == 1..Backends
Idle == [at |-> "idle", chat |-> 0]
Reading == [at |-> "reading", chat |-> 0]
Kickoff(k) == [at |-> "kickoff", chat |-> k]

Init ==
    /\ chat = [k \in ChatIds |-> "none"]
    /\ owner = [k \in ChatIds |-> 0]
    /\ gates = {}
    /\ call = [c \in Callers |-> Idle]
    /\ launched = 0
    /\ origin = [b \in BackendIds |-> 0]
    /\ heard = [k \in ChatIds |-> {}]

Resolve(c) ==
    /\ call[c] = Idle
    /\ call' = [call EXCEPT ![c] = Reading]
    /\ UNCHANGED <<chat, owner, gates, launched, origin, heard>>

Create(c) ==
    \E k \in ChatIds :
        /\ chat[k] = "none"
        /\ \A j \in ChatIds : j < k => chat[j] /= "none"
        /\ chat' = [chat EXCEPT ![k] = "waiting"]
        /\ gates' = {k}
        /\ call' = [call EXCEPT ![c] = Kickoff(k)]

(* The draft was read. Open the gate's chat, replace an ended one, or create the first. *)
Open(c) ==
    /\ call[c] = Reading
    /\ \/ /\ gates = {}
          /\ Create(c)
       \/ \E k \in gates :
            \/ /\ chat[k] = "live"
               /\ call' = [call EXCEPT ![c] = Idle]
               /\ UNCHANGED <<chat, gates>>
            \/ /\ chat[k] = "waiting" /\ JoinPending
               /\ call' = [call EXCEPT ![c] = Kickoff(k)]
               /\ UNCHANGED <<chat, gates>>
            \/ /\ chat[k] = "ended" \/ (chat[k] = "waiting" /\ ~JoinPending)
               /\ Create(c)
    /\ UNCHANGED <<owner, launched, origin, heard>>

Release(k) == [c \in Callers |-> IF call[c] = Kickoff(k) THEN Idle ELSE call[c]]

Launch(k) ==
    /\ launched < Backends
    /\ launched' = launched + 1
    /\ chat' = [chat EXCEPT ![k] = "live"]
    /\ owner' = [owner EXCEPT ![k] = launched + 1]
    /\ origin' = [origin EXCEPT ![launched + 1] = k]

(* The daemon is ready: every call waiting for this chat shares one start. *)
Start(k) ==
    /\ chat[k] = "waiting"
    /\ \E c \in Callers : call[c] = Kickoff(k)
    /\ Launch(k)
    /\ call' = Release(k)
    /\ UNCHANGED <<gates, heard>>

(* The daemon stayed away. The chat keeps the error, so a retry continues in a new chat. *)
StartFailed(k) ==
    /\ chat[k] = "waiting"
    /\ \E c \in Callers : call[c] = Kickoff(k)
    /\ chat' = [chat EXCEPT ![k] = "ended"]
    /\ call' = Release(k)
    /\ UNCHANGED <<owner, gates, launched, origin, heard>>

(* Text from a backend, on time or after its chat closed or moved to a newer backend. *)
Text(b) ==
    /\ origin[b] /= 0
    /\ LET k == origin[b] IN
        IF owner[k] = b \/ ~FenceEvents
        THEN /\ heard' = [heard EXCEPT ![k] = @ \cup {b}]
             /\ chat' = [chat EXCEPT ![k] = "live"]
        ELSE UNCHANGED <<chat, heard>>
    /\ UNCHANGED <<owner, gates, call, launched, origin>>

Close(k) ==
    /\ chat[k] = "live" /\ owner[k] /= 0
    /\ heard[k] /= {}
    /\ chat' = [chat EXCEPT ![k] = "ended"]
    /\ owner' = [owner EXCEPT ![k] = 0]
    /\ UNCHANGED <<gates, call, launched, origin, heard>>

(* The user writes in an ended chat, whether or not it still holds the gate. *)
Reopen(k) ==
    /\ chat[k] = "ended"
    /\ Launch(k)
    /\ UNCHANGED <<gates, call, heard>>

Next ==
    \/ \E c \in Callers : Resolve(c) \/ Open(c)
    \/ \E k \in ChatIds : Start(k) \/ StartFailed(k) \/ Close(k) \/ Reopen(k)
    \/ \E b \in BackendIds : Text(b)

Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ chat \in [ChatIds -> {"none", "waiting", "live", "ended"}]
    /\ owner \in [ChatIds -> 0..Backends]
    /\ gates \subseteq ChatIds
    /\ launched \in 0..Backends
    /\ origin \in [BackendIds -> 0..Chats]
    /\ heard \in [ChatIds -> SUBSET BackendIds]

OneGateChat == Cardinality(gates) <= 1

(* Every call that will start an agent agrees on the chat that holds the gate. *)
ResolveReusesChat ==
    \A c \in Callers : call[c].at = "kickoff" => call[c].chat \in gates

(* A chat runs only while it owns a backend: late text cannot revive a closed one. *)
ClosedStaysClosed ==
    \A k \in ChatIds : (chat[k] = "live") <=> (owner[k] /= 0)

(* A chat shows only its own backends, and a replacement never hears its predecessor. *)
OwnText ==
    \A k \in ChatIds : \A b \in heard[k] : origin[b] = k
====
