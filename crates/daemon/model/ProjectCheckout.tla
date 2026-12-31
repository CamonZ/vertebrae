---- MODULE ProjectCheckout ----
\* A project actor while its project is moved, removed and added again. A
\* dispatch takes two messages, so the project can be removed between them.
EXTENDS Naturals, Sequences

CONSTANTS
    Checkouts,
    None,
    Steps,
    MaxQueue,
    \* Whether "execute" checks the checkout, or only the "run" before it.
    CheckExecute,
    \* Whether a retiring actor waits for its running steps before it stops.
    WaitForSteps

VARIABLES
    checkout,
    alive,
    mailbox,
    phase,
    \* Where each step started; None also stands for "nowhere".
    root

vars == <<checkout, alive, mailbox, phase, root>>

Phases == {"new", "running", "reported", "delivered"}

TypeOK ==
    /\ checkout \in Checkouts \cup {None}
    /\ alive \in BOOLEAN
    /\ Len(mailbox) <= MaxQueue + 1
    /\ phase \in [Steps -> Phases]
    /\ root \in [Steps -> Checkouts \cup {None}]

Init ==
    /\ checkout \in Checkouts
    /\ alive = TRUE
    /\ mailbox = <<>>
    /\ phase = [s \in Steps |-> "new"]
    /\ root = [s \in Steps |-> None]

Send(message) ==
    /\ alive
    /\ Len(mailbox) < MaxQueue
    /\ mailbox' = Append(mailbox, message)

Configure(c) ==
    /\ Send([kind |-> "configure", value |-> c])
    /\ UNCHANGED <<checkout, alive, phase, root>>

\* Sacrum may deliver the same step again.
Dispatch(s) ==
    /\ Send([kind |-> "run", value |-> s])
    /\ UNCHANGED <<checkout, alive, phase, root>>

Finish(s) ==
    /\ phase[s] = "running"
    /\ Send([kind |-> "finished", value |-> s])
    /\ phase' = [phase EXCEPT ![s] = "reported"]
    /\ UNCHANGED <<checkout, alive, root>>

\* The actor is gone, so the next configuration starts another one.
AddAgain(c) ==
    /\ ~alive
    /\ alive' = TRUE
    /\ checkout' = c
    /\ UNCHANGED <<mailbox, phase, root>>

Starts(message) ==
    /\ message.kind = "execute"
    /\ phase[message.value] = "new"
    /\ CheckExecute => checkout /= None

Handle ==
    /\ alive
    /\ mailbox /= <<>>
    /\ LET message == Head(mailbox)
           rest == Tail(mailbox)
           s == message.value
           forwards == message.kind = "run" /\ checkout /= None
           checkoutAfter == IF message.kind = "configure" THEN s ELSE checkout
           phaseAfter ==
               CASE Starts(message) -> [phase EXCEPT ![s] = "running"]
                 [] message.kind = "finished" -> [phase EXCEPT ![s] = "delivered"]
                 [] OTHER -> phase
           busy == \E t \in Steps : phaseAfter[t] \in {"running", "reported"}
           stops == checkoutAfter = None /\ (WaitForSteps => ~busy)
       IN
           /\ checkout' = checkoutAfter
           /\ phase' = phaseAfter
           /\ root' = IF Starts(message) THEN [root EXCEPT ![s] = checkout] ELSE root
           /\ alive' = ~stops
           /\ mailbox' =
                  IF stops THEN <<>>
                  ELSE IF forwards THEN Append(rest, [kind |-> "execute", value |-> s])
                  ELSE rest

Next ==
    \/ \E c \in Checkouts \cup {None} : Configure(c)
    \/ \E s \in Steps : Dispatch(s) \/ Finish(s)
    \/ \E c \in Checkouts : AddAgain(c)
    \/ Handle

Spec == Init /\ [][Next]_vars

EveryStepHasACheckout == \A s \in Steps : phase[s] /= "new" => root[s] /= None

NoStepIsAbandoned == alive \/ \A s \in Steps : phase[s] \in {"new", "delivered"}

====
