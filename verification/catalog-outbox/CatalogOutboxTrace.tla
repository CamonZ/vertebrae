---- MODULE CatalogOutboxTrace ----
(*
 * Follows a recorded run. check.py writes the Recording module: Schedule is
 * the run's sequence of <<action, arguments>>, and Logged names the actions
 * that the recorder never misses. Such an action only happens when it is next.
 * The others, like the peer handling a reply, may happen at any time.
 *)
EXTENDS CatalogOutbox, Sequences, Recording

VARIABLE at  \* how much of Schedule has happened

Takes(step) ==
    IF step[1] \in Logged
    THEN /\ at < Len(Schedule)
         /\ Schedule[at + 1] = step
         /\ at' = at + 1
    ELSE UNCHANGED at

(* The relay between two daemons sees a write, but not which pass sent it. *)
Wrote(w, e) == IF "Send" \in Logged THEN <<"Send", e>> ELSE <<"Write", w, e>>

TraceInit == Init /\ at = 0

TraceNext ==
    \/ \E e \in Entities :
        \/ Takes(<<"Edit", e>>) /\ Edit(e)
        \/ Takes(<<"Delete", e>>) /\ Delete(e)
        \/ Takes(<<"Event", e>>) /\ Event(e)
    \/ Takes(<<"Cut">>) /\ Cut
    \/ Takes(<<"Restore">>) /\ Restore
    \/ Takes(<<"Crash">>) /\ Crash
    \/ Takes(<<"LoseCache">>) /\ LoseCache
    \/ \E p \in Projects : UNCHANGED at /\ (Recover(p) \/ Background(p))
    \/ \E w \in Workers :
        \/ \E k \in {"chat", "thread"} : Takes(<<"Read", w, k>>) /\ Read(w, k)
        \/ \E e \in Entities :
            \/ Takes(Wrote(w, e)) /\ Write(w, e)
            \/ UNCHANGED at /\ Skip(w, e)
        \/ UNCHANGED at /\ (Check(w) \/ Receive(w) \/ Finish(w))
====
