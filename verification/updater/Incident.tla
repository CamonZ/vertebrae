--------------------------- MODULE Incident ----------------------------
EXTENDS Naturals
VARIABLE phase, owner, raw, polls
vars == <<phase,owner,raw,polls>>
Init == phase = "update" /\ owner = "detached" /\ raw = 19968 /\ polls = 0
\* service::relaunch_registered_service_with, grouped unsuccessful polls.
Timeout ==
 /\ phase \in {"update","rollback"} /\ raw = 78 * 256
 /\ phase' = IF phase = "update" THEN "rollback" ELSE "failed"
 /\ polls' = polls + 20 /\ UNCHANGED <<owner,raw>>
Register ==
 /\ phase = "failed" /\ phase' = "contended" /\ owner = "detached"
 /\ UNCHANGED <<owner,raw,polls>>
Shutdown ==
 /\ phase = "contended" /\ owner' = "free" /\ phase' = "released"
 /\ UNCHANGED <<raw,polls>>
Acquire ==
 /\ phase = "released" /\ phase' = "healthy" /\ owner' = "managed"
 /\ UNCHANGED <<raw,polls>>
Next == Timeout \/ Register \/ Shutdown \/ Acquire \/ (phase = "healthy" /\ UNCHANGED vars)
ManagedAfterRepair == phase # "contended" \/ owner = "managed"
=============================================================================
