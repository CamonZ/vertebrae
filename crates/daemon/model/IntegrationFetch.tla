---- MODULE IntegrationFetch ----
\* Callers that need the integration branch of one repository, while its remote
\* moves on and can fail at any time. Only one of them fetches at a time.
EXTENDS Naturals

CONSTANTS
    Callers,
    None,
    MaxTip,
    \* Whether an outcome is shared only with those who asked before its fetch
    \* started, or with everyone who waited for it.
    ShareOnlyLater,
    \* Whether a failed fetch leaves its callers without a tip, or with the one
    \* fetched before.
    FailureCounts

VARIABLES
    \* The remote's tip. A rewritten branch is a new tip too.
    remote,
    phase,
    \* The remote's tip when each caller asked.
    asked,
    turn,
    \* What the running fetch read from the remote.
    read,
    \* The last fetch: who was waiting when it started, and its tip.
    last,
    \* The last tip that was fetched at all.
    fetched,
    answer

vars == <<remote, phase, asked, turn, read, last, fetched, answer>>

Tips == 1..MaxTip

TypeOK ==
    /\ remote \in Tips
    /\ phase \in [Callers -> {"idle", "waiting", "fetching", "answered"}]
    /\ asked \in [Callers -> Tips]
    /\ turn \in Callers \cup {None}
    /\ read \in Tips \cup {None}
    /\ last \in [for : SUBSET Callers, tip : Tips \cup {None}]
    /\ fetched \in Tips \cup {None}
    /\ answer \in [Callers -> Tips \cup {None}]

Init ==
    /\ remote = 1
    /\ phase = [c \in Callers |-> "idle"]
    /\ asked = [c \in Callers |-> 1]
    /\ turn = None
    /\ read = None
    /\ last = [for |-> {}, tip |-> None]
    /\ fetched = None
    /\ answer = [c \in Callers |-> None]

Advance ==
    /\ remote < MaxTip
    /\ remote' = remote + 1
    /\ UNCHANGED <<phase, asked, turn, read, last, fetched, answer>>

Ask(c) ==
    /\ phase[c] \in {"idle", "answered"}
    /\ phase' = [phase EXCEPT ![c] = "waiting"]
    /\ asked' = [asked EXCEPT ![c] = remote]
    /\ answer' = [answer EXCEPT ![c] = None]
    \* An outcome from before this request is not for this caller.
    /\ last' = IF ShareOnlyLater THEN [last EXCEPT !.for = @ \ {c}] ELSE last
    /\ UNCHANGED <<remote, turn, read, fetched>>

Waiting == {c \in Callers : phase[c] = "waiting"}

Share(c) ==
    /\ turn = None
    /\ phase[c] = "waiting"
    /\ c \in last.for
    /\ phase' = [phase EXCEPT ![c] = "answered"]
    /\ answer' = [answer EXCEPT ![c] = last.tip]
    /\ UNCHANGED <<remote, asked, turn, read, last, fetched>>

Start(c) ==
    /\ turn = None
    /\ phase[c] = "waiting"
    /\ c \notin last.for
    /\ turn' = c
    /\ phase' = [phase EXCEPT ![c] = "fetching"]
    /\ last' = [for |-> Waiting, tip |-> None]
    /\ UNCHANGED <<remote, asked, read, fetched, answer>>

Read ==
    /\ turn /= None
    /\ read = None
    /\ read' = remote
    /\ UNCHANGED <<remote, phase, asked, turn, last, fetched, answer>>

\* Also while the remote's tip is read, and after it, when its commits are not
\* there anymore.
End(tip) ==
    /\ turn /= None
    /\ phase' = [phase EXCEPT ![turn] = "answered"]
    /\ answer' = [answer EXCEPT ![turn] = tip]
    /\ last' = [last EXCEPT
                    !.for = IF ShareOnlyLater THEN @ ELSE @ \cup Waiting,
                    !.tip = tip]
    /\ turn' = None
    /\ read' = None
    /\ UNCHANGED <<remote, asked>>

Succeed == read /= None /\ End(read) /\ fetched' = read

Fail == End(IF FailureCounts THEN None ELSE fetched) /\ UNCHANGED fetched

Next ==
    \/ Advance
    \/ \E c \in Callers : Ask(c) \/ Share(c) \/ Start(c)
    \/ Read
    \/ Succeed
    \/ Fail

Spec == Init /\ [][Next]_vars

\* New work never starts from a tip the remote had already left when it asked.
NoStaleStart == \A c \in Callers : answer[c] /= None => answer[c] >= asked[c]

====
