----------------------------- MODULE GateAnswer -----------------------------
(* An answer to a human_input gate, delivered more than once, on its way to   *)
(* the prompt of the next step. README.md maps the actions to the code.       *)
EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS
    Deliveries,   \* requests that try to resolve the same gate
    Blank,        \* the empty answer, and what Liquid renders for a missing path
    Answers,      \* what a delivery may carry, Blank included
    Reference,    \* "qualified": the prompt reads execution.previous_output
                  \* "bare": it reads previous_output, which prompts do not have
    Validates,    \* the output schema refuses a blank answer
    Locks         \* the gate is locked from the check to the commit

VARIABLES
    carried,      \* the answer in each delivery
    pc,           \* where each delivery is
    lock,         \* the delivery that holds the gate's row, or "none"
    recorded,     \* answers committed as the gate's output, oldest first
    prompts       \* what the next step was asked, once per dispatch

vars == <<carried, pc, lock, recorded, prompts>>

TypeOK ==
    /\ carried \in [Deliveries -> Answers]
    /\ pc \in [Deliveries -> {"sent", "checked", "accepted", "refused"}]
    /\ lock \in Deliveries \cup {"none"}
    /\ recorded \in Seq(Answers)
    /\ prompts \in Seq(Answers)

Init ==
    /\ carried \in [Deliveries -> Answers]
    /\ pc = [d \in Deliveries |-> "sent"]
    /\ lock = "none"
    /\ recorded = <<>>
    /\ prompts = <<>>

Acceptable(d) ==
    /\ recorded = <<>>
    /\ Validates => carried[d] # Blank

Check(d) ==
    /\ pc[d] = "sent"
    /\ lock = "none"
    /\ pc' = [pc EXCEPT ![d] = IF Acceptable(d) THEN "checked" ELSE "refused"]
    /\ lock' = IF Locks /\ Acceptable(d) THEN d ELSE "none"
    /\ UNCHANGED <<carried, recorded, prompts>>

Commit(d) ==
    /\ pc[d] = "checked"
    /\ pc' = [pc EXCEPT ![d] = "accepted"]
    /\ lock' = "none"
    /\ recorded' = Append(recorded, carried[d])
    /\ UNCHANGED <<carried, prompts>>

Dispatch ==
    /\ Len(prompts) < Len(recorded)
    /\ prompts' = Append(prompts, IF Reference = "qualified"
                                  THEN recorded[Len(prompts) + 1] ELSE Blank)
    /\ UNCHANGED <<carried, pc, lock, recorded>>

Next == Dispatch \/ \E d \in Deliveries : Check(d) \/ Commit(d)

Spec == Init /\ [][Next]_vars /\ WF_vars(Next)

BlankNeverRecorded == \A i \in 1..Len(recorded) : recorded[i] # Blank
ResolvedOnce == Cardinality({d \in Deliveries : pc[d] = "accepted"}) <= 1
PromptCarriesAnswer == \A i \in 1..Len(prompts) : prompts[i] = recorded[i]

AnswerArrives ==
    (\E d \in Deliveries : carried[d] # Blank) => <>(Len(prompts) = 1)
=============================================================================
