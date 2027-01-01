------------------------ MODULE ResourceAdmission ------------------------
(* Steps of several projects ask one machine for memory. Each step has its   *)
(* own project actor, so their admissions interleave. Sacrum may repeat a    *)
(* dispatch, other programs take memory, and the daemon may restart.         *)
EXTENDS Naturals, FiniteSets

CONSTANTS
    Steps,
    Size,         \* what each step asks for
    Capacity,
    MaxPressure,  \* changes of what other programs use
    Fresh,        \* an expired sample is not used
    Atomic,       \* the check and the reservation are one step
    Held,         \* a reservation lasts until the processes have ended
    Once          \* a step starts only from a receipt that was not started

VARIABLES
    others,       \* what other programs use
    pressure,
    sample,       \* what the last sample found free, or Missing
    receipt,
    pc,
    reserved,     \* the steps with a reservation
    alive,        \* the steps whose processes run
    launches,
    overcommitted

vars == <<others, pressure, sample, receipt, pc, reserved, alive, launches, overcommitted>>

Missing == Capacity + 1
Need(steps) == Size * Cardinality(steps)

TypeOK ==
    /\ others \in 0..Capacity
    /\ pressure \in 0..MaxPressure
    /\ sample \in 0..Missing
    /\ receipt \in [Steps -> {"none", "received", "started", "finished"}]
    /\ pc \in [Steps -> {"idle", "checked", "reserved", "running", "ending"}]
    /\ reserved \subseteq Steps
    /\ alive \subseteq Steps
    /\ launches \in [Steps -> 0..2]
    /\ overcommitted \in BOOLEAN

Init ==
    /\ others \in 0..Capacity
    /\ pressure = 0
    /\ sample = Missing
    /\ receipt = [s \in Steps |-> "none"]
    /\ pc = [s \in Steps |-> "idle"]
    /\ reserved = {}
    /\ alive = {}
    /\ launches = [s \in Steps |-> 0]
    /\ overcommitted = FALSE

Go(s, to) == pc' = [pc EXCEPT ![s] = to]
Mark(s, to) == receipt' = [receipt EXCEPT ![s] = to]

\* The running steps may use nothing yet or all they reserved.
Measure ==
    /\ \E used \in {0, Need(alive)} :
        sample' = IF others + used > Capacity THEN 0 ELSE Capacity - others - used
    /\ UNCHANGED <<others, pressure, receipt, pc, reserved, alive, launches, overcommitted>>

\* Assumes that a sample expires before a change that it missed matters.
Pressure ==
    /\ pressure < MaxPressure
    /\ pressure' = pressure + 1
    /\ others' \in 0..Capacity
    /\ sample' = IF Fresh THEN Missing ELSE sample
    /\ UNCHANGED <<receipt, pc, reserved, alive, launches, overcommitted>>

Deliver(s) ==
    /\ receipt[s] = "none"
    /\ Mark(s, "received")
    /\ UNCHANGED <<others, pressure, sample, pc, reserved, alive, launches, overcommitted>>

Fits(s) == sample # Missing /\ Need(reserved \cup {s}) <= sample
Attempt(s) == pc[s] = "idle" /\ (receipt[s] = "received" \/ (~Once /\ receipt[s] = "started"))

Reserve(s) ==
    /\ reserved' = reserved \cup {s}
    /\ overcommitted' = (overcommitted \/ Need(reserved' \cup alive) > Capacity - others)
    /\ Go(s, "reserved")

Admit(s) ==
    /\ Atomic
    /\ Attempt(s)
    /\ Fits(s)
    /\ Reserve(s)
    /\ UNCHANGED <<others, pressure, sample, receipt, alive, launches>>

Check(s) ==
    /\ ~Atomic
    /\ Attempt(s)
    /\ Fits(s)
    /\ Go(s, "checked")
    /\ UNCHANGED <<others, pressure, sample, receipt, reserved, alive, launches, overcommitted>>

ReserveLater(s) ==
    /\ pc[s] = "checked"
    /\ Reserve(s)
    /\ UNCHANGED <<others, pressure, sample, receipt, alive, launches>>

\* Sacrum did not confirm that the step runs. It is tried again later.
Withdraw(s) ==
    /\ pc[s] = "reserved"
    /\ reserved' = reserved \ {s}
    /\ Go(s, "idle")
    /\ UNCHANGED <<others, pressure, sample, receipt, alive, launches, overcommitted>>

Launch(s) ==
    /\ pc[s] = "reserved"
    /\ Mark(s, "started")
    /\ Go(s, "running")
    /\ alive' = alive \cup {s}
    /\ launches' = [launches EXCEPT ![s] = IF @ < 2 THEN @ + 1 ELSE @]
    /\ UNCHANGED <<others, pressure, sample, reserved, overcommitted>>

\* The result is known while the processes still close.
Result(s) ==
    /\ pc[s] = "running"
    /\ Go(s, "ending")
    /\ reserved' = IF Held THEN reserved ELSE reserved \ {s}
    /\ UNCHANGED <<others, pressure, sample, receipt, alive, launches, overcommitted>>

End(s) ==
    /\ pc[s] = "ending"
    /\ Go(s, "idle")
    /\ Mark(s, "finished")
    /\ reserved' = reserved \ {s}
    /\ alive' = alive \ {s}
    /\ UNCHANGED <<others, pressure, sample, launches, overcommitted>>

\* A cancelled step that waits is recorded as finished.
Cancel(s) ==
    /\ pc[s] = "idle"
    /\ receipt[s] = "received"
    /\ Mark(s, "finished")
    /\ UNCHANGED <<others, pressure, sample, pc, reserved, alive, launches, overcommitted>>

\* Only the receipts survive. The processes end with the daemon.
Restart ==
    /\ sample' = Missing
    /\ pc' = [s \in Steps |-> "idle"]
    /\ reserved' = {}
    /\ alive' = {}
    /\ UNCHANGED <<others, pressure, receipt, launches, overcommitted>>

Step(s) ==
    \/ Deliver(s) \/ Admit(s) \/ Check(s) \/ ReserveLater(s)
    \/ Withdraw(s) \/ Launch(s) \/ Result(s) \/ End(s) \/ Cancel(s)

Next == (\E s \in Steps : Step(s)) \/ Measure \/ Pressure \/ Restart

Spec == Init /\ [][Next]_vars

\* No step was admitted beyond what other programs and live steps left.
NeverOvercommitted == ~overcommitted
StartsOnce == \A s \in Steps : launches[s] <= 1
LedgerIsLive ==
    /\ alive \subseteq reserved
    /\ \A s \in reserved : pc[s] \in {"reserved", "running", "ending"}
=============================================================================
