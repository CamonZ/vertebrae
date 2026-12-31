---- MODULE RegistrationRetry ----
(* Automatic registration while the user reconnects at one URL. Every token
   belongs to its own account. README.md maps the actions. *)
EXTENDS Naturals
CONSTANTS Tokens, Changes,
          Track,    \* a new token permits another attempt
          Compare,  \* a token that is already saved does not
          Hold,     \* no attempt starts until a connection is rechecked
          Recheck   \* an answer about a replaced token is not shown
VARIABLES saved, typed, changed, revision, connect, enrolled, view,
          attempted, register, sent, sentRevision, tries, needless
vars == <<saved, typed, changed, revision, connect, enrolled, view,
          attempted, register, sent, sentRevision, tries, needless>>

Registered == enrolled = saved
Quiet == connect = "idle" /\ register = "idle"

Init == /\ saved = 1 /\ typed = 1 /\ changed = 0 /\ revision = 0 /\ connect = "idle"
        /\ enrolled = 0 /\ view = "missing" /\ attempted = 99 /\ register = "idle"
        /\ sent = 1 /\ sentRevision = 0 /\ tries = 0 /\ needless = FALSE

Connect(token) == /\ connect = "idle" /\ (token # saved => changed < Changes)
                  /\ typed' = token /\ connect' = "saving"
                  /\ UNCHANGED <<saved, changed, revision, enrolled, view, attempted,
                                 register, sent, sentRevision, tries, needless>>

Save == LET new == typed # saved IN
        /\ connect = "saving" /\ connect' = "checking" /\ saved' = typed
        /\ changed' = IF new THEN changed + 1 ELSE changed
        /\ revision' = IF Track /\ (new \/ ~Compare) /\ revision <= Changes
                       THEN revision + 1 ELSE revision
        /\ tries' = IF new THEN 0 ELSE tries
        /\ UNCHANGED <<typed, enrolled, view, attempted, register, sent, sentRevision, needless>>

SaveFails == /\ connect = "saving" /\ connect' = "idle"
             /\ UNCHANGED <<saved, typed, changed, revision, enrolled, view, attempted,
                            register, sent, sentRevision, tries, needless>>

\* A computer that looks registered forgets its attempt (99 is none).
See(answer) == /\ view' = answer
               /\ attempted' = IF answer = "ready" THEN 99 ELSE attempted

Check == /\ connect = "checking" \/ register = "rechecking"
         /\ See(IF Registered THEN "ready" ELSE "missing")
         /\ connect' = IF connect = "checking" THEN "idle" ELSE connect
         /\ register' = IF register = "rechecking" THEN "idle" ELSE register
         /\ UNCHANGED <<saved, typed, changed, revision, enrolled, sent, sentRevision, tries, needless>>

CanAttempt == /\ view = "missing" /\ register = "idle" /\ attempted # revision
              /\ (Hold => connect = "idle")

Send == register' = "running" /\ sent' = saved /\ sentRevision' = revision

Attempt == /\ CanAttempt /\ Send /\ attempted' = revision /\ tries' = tries + 1
           /\ needless' = (needless \/ Registered)
           /\ UNCHANGED <<saved, typed, changed, revision, connect, enrolled, view>>

TryAgain == /\ view = "missing" /\ register = "idle" /\ attempted # 99 /\ Send
            /\ UNCHANGED <<saved, typed, changed, revision, connect, enrolled, view,
                           attempted, tries, needless>>

Accept == /\ register = "running" /\ enrolled' = sent
          /\ IF Recheck /\ sentRevision # revision
             THEN register' = "rechecking" /\ UNCHANGED <<view, attempted>>
             ELSE register' = "idle" /\ See("ready")
          /\ UNCHANGED <<saved, typed, changed, revision, connect, sent, sentRevision, tries, needless>>

Reject == /\ register = "running" /\ register' = "idle"
          /\ UNCHANGED <<saved, typed, changed, revision, connect, enrolled, view,
                         attempted, sent, sentRevision, tries, needless>>

Next == \/ \E token \in 1..Tokens : Connect(token)
        \/ Save \/ SaveFails \/ Check \/ Attempt \/ TryAgain \/ Accept \/ Reject

AtMostOne == tries <= 1
\* Once nothing is due or in flight, an unregistered computer has used its attempt.
Retried == (Quiet /\ view = "missing" /\ ~CanAttempt) => tries = 1
NotNeedless == ~needless
Honest == (Quiet /\ view = "ready") => Registered
====
