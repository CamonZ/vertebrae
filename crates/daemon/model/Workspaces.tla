---- MODULE Workspaces ----
\* Requests to prepare and remove the workspaces of two tickets, while the
\* remote moves on, agents work, and any request can be killed at any time.
EXTENDS Naturals, FiniteSets

CONSTANTS
    Tickets,
    Requests,
    None,
    MaxTip,
    \* One request at a time works on a ticket's workspace.
    Exclusive,
    \* A new workspace starts from a tip fetched for it, not one from before.
    FetchFirst,
    \* A retry starts from the recorded commit, not from a new tip.
    KeepBase,
    \* A branch someone else has is not taken.
    ClaimBranch,
    \* A worktree that Git had not finished is made again.
    RemakePartial,
    \* A branch with unpublished commits is not removed.
    CheckPublished,
    \* A branch that moved since that check is not deleted.
    CompareTip

VARIABLES
    remote,
    \* Whether the short IDs of both tickets are the same, and so the names of
    \* their branches.
    clash,
    phase, ticket, asked, got,
    lock,
    \* The recorded base of each ticket's workspace, and the remote's tip when
    \* the request that recorded it asked.
    base, since,
    tree,
    \* Whether the worktree was handed out, and every base told since the record.
    used, told,
    dirty, unpublished,
    lost

request == <<phase, ticket, asked, got>>
work == <<dirty, unpublished>>
vars == <<remote, clash, request, lock, base, since, tree, used, told, work, lost>>

Tips == 1..MaxTip

TypeOK ==
    /\ remote \in Tips
    /\ clash \in BOOLEAN
    /\ phase \in [Requests -> {"idle", "prepare", "fetched", "clear", "add", "adding",
                               "remove", "checked", "forget"}]
    /\ ticket \in [Requests -> Tickets]
    /\ asked \in [Requests -> Tips]
    /\ got \in [Requests -> Tips]
    /\ lock \in [Tickets -> SUBSET Requests]
    /\ base \in [Tickets -> Tips \cup {None}]
    /\ since \in [Tickets -> Tips]
    /\ tree \in [Tickets -> {"none", "partial", "ready"}]
    /\ used \in [Tickets -> BOOLEAN]
    /\ told \in [Tickets -> SUBSET Tips]
    /\ dirty \in [Tickets -> BOOLEAN]
    /\ unpublished \in [Tickets -> BOOLEAN]
    /\ lost \in BOOLEAN

Init ==
    /\ remote = 1
    /\ clash \in BOOLEAN
    /\ phase = [r \in Requests |-> "idle"]
    /\ ticket = [r \in Requests |-> CHOOSE t \in Tickets : TRUE]
    /\ asked = [r \in Requests |-> 1]
    /\ got = [r \in Requests |-> 1]
    /\ lock = [t \in Tickets |-> {}]
    /\ base = [t \in Tickets |-> None]
    /\ since = [t \in Tickets |-> 1]
    /\ tree = [t \in Tickets |-> "none"]
    /\ used = [t \in Tickets |-> FALSE]
    /\ told = [t \in Tickets |-> {}]
    /\ dirty = [t \in Tickets |-> FALSE]
    /\ unpublished = [t \in Tickets |-> FALSE]
    /\ lost = FALSE

Advance ==
    /\ remote < MaxTip
    /\ remote' = remote + 1
    /\ UNCHANGED <<clash, request, lock, base, since, tree, used, told, work, lost>>

Go(r, next) == phase' = [phase EXCEPT ![r] = next]

Begin(r, t, what) ==
    /\ phase[r] = "idle"
    /\ Exclusive => lock[t] = {}
    /\ Go(r, what)
    /\ ticket' = [ticket EXCEPT ![r] = t]
    /\ asked' = [asked EXCEPT ![r] = remote]
    /\ got' = [got EXCEPT ![r] = 1]
    /\ lock' = [lock EXCEPT ![t] = @ \cup {r}]
    /\ UNCHANGED <<remote, clash, base, since, tree, used, told, work, lost>>

\* The request ends, at its end or anywhere before. What it did stays.
End(r) ==
    /\ Go(r, "idle")
    /\ lock' = [lock EXCEPT ![ticket[r]] = @ \ {r}]
    /\ UNCHANGED <<ticket, asked, got>>

Die(r) ==
    /\ phase[r] /= "idle"
    /\ End(r)
    /\ UNCHANGED <<remote, clash, base, since, tree, used, told, work, lost>>

Keep(r) == UNCHANGED <<ticket, asked, got, lock>>

Fetch(r) ==
    /\ phase[r] = "prepare"
    /\ base[ticket[r]] = None \/ ~KeepBase
    /\ Go(r, "fetched")
    /\ got' = [got EXCEPT ![r] = IF FetchFirst THEN remote ELSE @]
    /\ UNCHANGED <<remote, clash, ticket, asked, lock, base, since, tree, used, told, work, lost>>

Others(t) == {o \in Tickets \ {t} : clash /\ base[o] /= None}

Claim(r) ==
    LET t == ticket[r] IN
    /\ phase[r] = "fetched"
    /\ ClaimBranch => Others(t) = {}
    /\ base[t] = None \/ ~KeepBase
    /\ Go(r, "clear")
    /\ base' = [base EXCEPT ![t] = got[r]]
    /\ since' = [since EXCEPT ![t] = asked[r]]
    /\ Keep(r)
    /\ UNCHANGED <<remote, clash, tree, used, told, work, lost>>

Reuse(r) ==
    /\ phase[r] = "prepare"
    /\ KeepBase
    /\ base[ticket[r]] /= None
    /\ Go(r, "clear")
    /\ Keep(r)
    /\ UNCHANGED <<remote, clash, base, since, tree, used, told, work, lost>>

Answer(r) ==
    LET t == ticket[r] IN
    /\ End(r)
    /\ base[t] /= None
    /\ used' = [used EXCEPT ![t] = TRUE]
    /\ told' = [told EXCEPT ![t] = @ \cup {base[t]}]

\* Look at the worktree. Deleting an unfinished one is a step of its own.
Look(r) ==
    LET t == ticket[r] IN
    /\ phase[r] = "clear"
    /\ UNCHANGED <<remote, clash, base, since, tree, work, lost>>
    /\ IF tree[t] = "ready" \/ (tree[t] = "partial" /\ ~RemakePartial)
       THEN Answer(r)
       ELSE Go(r, "add") /\ Keep(r) /\ UNCHANGED <<used, told>>

\* Delete what is there, and let Git begin a new worktree.
Add(r) ==
    LET t == ticket[r] IN
    /\ phase[r] = "add"
    /\ base[t] /= None
    /\ Go(r, "adding")
    /\ tree' = [tree EXCEPT ![t] = "partial"]
    /\ lost' = (lost \/ dirty[t])
    /\ dirty' = [dirty EXCEPT ![t] = FALSE]
    /\ Keep(r)
    /\ UNCHANGED <<remote, clash, base, since, used, told, unpublished>>

Finish(r) ==
    LET t == ticket[r] IN
    /\ phase[r] = "adding"
    /\ tree' = [tree EXCEPT ![t] = "ready"]
    /\ Answer(r)
    /\ UNCHANGED <<remote, clash, base, since, work, lost>>

Check(r) ==
    LET t == ticket[r] IN
    /\ phase[r] = "remove"
    /\ base[t] /= None
    /\ CheckPublished => ~unpublished[t]
    /\ Go(r, "checked")
    \* The commit the branch is at: 1 when all of it is published.
    /\ got' = [got EXCEPT ![r] = IF unpublished[t] THEN 2 ELSE 1]
    /\ UNCHANGED <<remote, clash, ticket, asked, lock, base, since, tree, used, told, work, lost>>

\* Git itself refuses while there are changes.
RemoveTree(r) ==
    LET t == ticket[r] IN
    /\ phase[r] = "checked"
    /\ ~dirty[t]
    /\ Go(r, "forget")
    /\ tree' = [tree EXCEPT ![t] = "none"]
    /\ used' = [used EXCEPT ![t] = FALSE]
    /\ Keep(r)
    /\ UNCHANGED <<remote, clash, base, since, told, work, lost>>

Forget(r) ==
    LET t == ticket[r] IN
    /\ phase[r] = "forget"
    /\ CompareTip => got[r] = IF unpublished[t] THEN 2 ELSE 1
    /\ End(r)
    /\ base' = [base EXCEPT ![t] = None]
    /\ told' = [told EXCEPT ![t] = {}]
    /\ lost' = (lost \/ unpublished[t])
    /\ unpublished' = [unpublished EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<remote, clash, since, tree, used, dirty>>

Edit(t) ==
    /\ used[t] /\ tree[t] = "ready"
    /\ dirty' = [dirty EXCEPT ![t] = TRUE]
    /\ UNCHANGED <<remote, clash, request, lock, base, since, tree, used, told, unpublished, lost>>

Commit(t) ==
    /\ dirty[t]
    /\ dirty' = [dirty EXCEPT ![t] = FALSE]
    /\ unpublished' = [unpublished EXCEPT ![t] = TRUE]
    /\ UNCHANGED <<remote, clash, request, lock, base, since, tree, used, told, lost>>

Publish(t) ==
    /\ unpublished[t]
    /\ unpublished' = [unpublished EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<remote, clash, request, lock, base, since, tree, used, told, dirty, lost>>

Next ==
    \/ Advance
    \/ \E r \in Requests :
        \/ \E t \in Tickets : Begin(r, t, "prepare") \/ Begin(r, t, "remove")
        \/ Die(r) \/ Fetch(r) \/ Claim(r) \/ Reuse(r) \/ Look(r) \/ Add(r) \/ Finish(r)
        \/ Check(r) \/ RemoveTree(r) \/ Forget(r)
    \/ \E t \in Tickets : Edit(t) \/ Commit(t) \/ Publish(t)

Spec == Init /\ [][Next]_vars

\* Everyone who is given a workspace is told the same base.
OneBase == \A t \in Tickets : Cardinality(told[t]) <= 1

FreshStart == \A t \in Tickets : base[t] /= None => base[t] >= since[t]

OwnBranch == \A t, o \in Tickets :
    t /= o /\ clash => base[t] = None \/ base[o] = None

\* Nobody is given a worktree that is not finished.
Complete == \A t \in Tickets : used[t] => tree[t] = "ready"

NothingLost == ~lost

====
