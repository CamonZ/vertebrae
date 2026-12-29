---- MODULE ParakeetInstall ----
(*
 * Installing the speech model across two pinned revisions, retries, cancels
 * and restarts. README.md maps the actions to the code.
 *
 * A folder's value is what its files are: a revision, "bad" bytes of the
 * right size, "partial" or "none".
 *
 * Broken turns off one guard, for the negative controls.
 *)
EXTENDS Naturals, FiniteSets

CONSTANTS Revisions, Attempts, MaxDownloads, Broken

VARIABLES
    current,    \* the revision this version of the app pins
    accepted,   \* the revision the saved license decision covers
    grant,      \* what the decision covered when each attempt started
    job,        \* how far each attempt got
    cancelled,  \* attempts the user asked to stop
    staged,     \* the download folder of each revision
    installed,  \* the installed folder of each revision
    downloads   \* attempts that reached the network

vars == <<current, accepted, grant, job, cancelled, staged, installed, downloads>>

Contents == Revisions \cup {"bad", "partial", "none"}
BeforeActivation == {"started", "fetching", "verifying"}
Phases == BeforeActivation \cup {"idle", "activating", "settling"}
Whole(content) == content \in Revisions \cup {"bad"}
Ready == installed[current] = current
Quiet == \A a \in Attempts : job[a] = "idle"
Others(folders) == [r \in Revisions |-> IF r = current THEN folders[r] ELSE "none"]

Init ==
    /\ current \in Revisions
    /\ accepted = "none"
    /\ grant = [a \in Attempts |-> "none"]
    /\ job = [a \in Attempts |-> "idle"]
    /\ cancelled = [a \in Attempts |-> FALSE]
    /\ staged = [r \in Revisions |-> "none"]
    /\ installed = [r \in Revisions |-> "none"]
    /\ downloads = 0

TypeOK ==
    /\ current \in Revisions
    /\ accepted \in Revisions \cup {"none"}
    /\ grant \in [Attempts -> Revisions \cup {"none"}]
    /\ job \in [Attempts -> Phases]
    /\ cancelled \in [Attempts -> BOOLEAN]
    /\ staged \in [Revisions -> Contents]
    /\ installed \in [Revisions -> Contents]
    /\ downloads \in 0..MaxDownloads

To(a, phase) == job' = [job EXCEPT ![a] = phase]

Accept ==
    /\ accepted' = current
    /\ UNCHANGED <<current, grant, job, cancelled, staged, installed, downloads>>

\* The saved decision is deleted or damaged.
LoseConsent ==
    /\ accepted' = "none"
    /\ UNCHANGED <<current, grant, job, cancelled, staged, installed, downloads>>

\* The first try or a retry. A call during another attempt changes nothing.
Start(a) ==
    /\ job[a] = "idle"
    /\ \A b \in Attempts : job[b] = "idle" \/ (Broken = "orphan" /\ cancelled[b])
    /\ accepted = current \/ Broken = "consent"
    /\ ~Ready \/ Broken = "refetch"
    /\ To(a, "started")
    /\ grant' = [grant EXCEPT ![a] = accepted]
    /\ cancelled' = [cancelled EXCEPT ![a] = FALSE]
    /\ staged' = Others(staged)
    /\ installed' = IF Broken = "eager" THEN Others(installed) ELSE installed
    /\ UNCHANGED <<current, accepted, downloads>>

Fetch(a) ==
    /\ job[a] = "started"
    /\ ~cancelled[a]
    /\ ~Whole(staged[current])
    /\ downloads < MaxDownloads
    /\ To(a, "fetching")
    /\ downloads' = downloads + 1
    /\ UNCHANGED <<current, accepted, grant, cancelled, staged, installed>>

\* An earlier attempt got every byte.
Reuse(a) ==
    /\ job[a] = "started"
    /\ Whole(staged[current])
    /\ To(a, "verifying")
    /\ UNCHANGED <<current, accepted, grant, cancelled, staged, installed, downloads>>

\* The server may send anything, another revision's files included.
Receive(a, content) ==
    /\ job[a] = "fetching"
    /\ content # "none"
    /\ staged' = [staged EXCEPT ![current] = content]
    /\ To(a, IF Whole(content) THEN "verifying" ELSE "fetching")
    /\ UNCHANGED <<current, accepted, grant, cancelled, installed, downloads>>

Verify(a) ==
    /\ job[a] = "verifying"
    /\ ~cancelled[a]
    /\ staged[current] = current \/ Broken = "verify"
    /\ To(a, "activating")
    /\ UNCHANGED <<current, accepted, grant, cancelled, staged, installed, downloads>>

\* The files that did match may stay.
Discard(a, left) ==
    /\ job[a] = "verifying"
    /\ staged[current] # current
    /\ left \in {"none", "partial"}
    /\ staged' = [staged EXCEPT ![current] = left]
    /\ To(a, "idle")
    /\ UNCHANGED <<current, accepted, grant, cancelled, installed, downloads>>

Activate(a) ==
    /\ job[a] = "activating"
    /\ IF Broken = "torn" /\ installed[current] = "none"
       THEN /\ installed' = [installed EXCEPT ![current] = "partial"]
            /\ UNCHANGED <<staged, job>>
       ELSE /\ installed' = [installed EXCEPT ![current] = staged[current]]
            /\ staged' = [staged EXCEPT ![current] = "none"]
            /\ To(a, "settling")
    /\ UNCHANGED <<current, accepted, grant, cancelled, downloads>>

Settle(a) ==
    /\ job[a] = "settling"
    /\ installed' = Others(installed)
    /\ To(a, "idle")
    /\ UNCHANGED <<current, accepted, grant, cancelled, staged, downloads>>

\* No space, a lost connection or a disk error, at any step.
Fail(a) ==
    /\ job[a] # "idle"
    /\ To(a, "idle")
    /\ UNCHANGED <<current, accepted, grant, cancelled, staged, installed, downloads>>

Cancel(a) ==
    /\ job[a] # "idle"
    /\ cancelled' = [cancelled EXCEPT ![a] = TRUE]
    /\ UNCHANGED <<current, accepted, grant, job, staged, installed, downloads>>

\* The user's cancel returns when the attempt is idle. One that is already
\* activating completes instead.
Stop(a) ==
    /\ cancelled[a]
    /\ job[a] \in BeforeActivation
    /\ staged' = [r \in Revisions |-> "none"]
    /\ To(a, "idle")
    /\ UNCHANGED <<current, accepted, grant, cancelled, installed, downloads>>

\* A crash or a quit, then this version of the app or another one.
Restart(r) ==
    /\ current' = r
    /\ job' = [a \in Attempts |-> "idle"]
    /\ cancelled' = [a \in Attempts |-> FALSE]
    /\ UNCHANGED <<accepted, grant, staged, installed, downloads>>

\* Startup finishes the cleanup of an install that did not get to it.
Tidy ==
    /\ Quiet
    /\ Ready
    /\ installed' = Others(installed)
    /\ staged' = [r \in Revisions |-> "none"]
    /\ UNCHANGED <<current, accepted, grant, job, cancelled, downloads>>

Next ==
    \/ Accept \/ LoseConsent \/ Tidy
    \/ \E r \in Revisions : Restart(r)
    \/ \E a \in Attempts :
        \/ Start(a) \/ Fetch(a) \/ Reuse(a) \/ Verify(a) \/ Activate(a) \/ Settle(a)
        \/ Fail(a) \/ Cancel(a) \/ Stop(a)
        \/ \E content \in Contents : Receive(a, content) \/ Discard(a, content)

(* A cancelled attempt gets to run, and an activation ends. *)
Fairness ==
    \A a \in Attempts : WF_vars(Stop(a)) /\ WF_vars(Activate(a)) /\ WF_vars(Settle(a))

Spec == Init /\ [][Next]_vars /\ Fairness
Unfair == Init /\ [][Next]_vars

OneInstall == Cardinality({a \in Attempts : job[a] # "idle"}) <= 1

\* Nothing partial, unverified or of another revision is ever installed.
InstalledIsVerified == \A r \in Revisions : installed[r] \in {r, "none"}

FetchNeedsConsent ==
    [][downloads' # downloads =>
        \E a \in Attempts : job[a] = "started" /\ job'[a] = "fetching" /\ grant[a] = current]_vars

InstalledNeedsNoNetwork == [][downloads' # downloads => ~Ready]_vars

\* An installed revision goes only after the one that replaces it is in place.
LastValidKept ==
    [][\A r \in Revisions : installed[r] = r /\ installed'[r] # r => Ready]_vars

CancelEnds == \A a \in Attempts : cancelled[a] ~> job[a] = "idle"
====
