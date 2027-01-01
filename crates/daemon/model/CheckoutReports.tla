---- MODULE CheckoutReports ----
\* What Sacrum is told about one project's checkout on one connection, while
\* rounds of discovery, also one of an earlier connection, still change it.
\* There is no heartbeat, which would report again.
EXTENDS Naturals, Sequences

CONSTANTS
    MaxChanges,
    \* Whether a round of an earlier connection also asks for the memberships.
    AskAfterEarlier,
    \* Whether an observation counts only for the checkout still served.
    CheckRoot,
    \* Whether an observation is dropped while newer memberships are awaited.
    DropWhileAsking

None == 0

VARIABLES
    \* The checkout in the registry and the one the daemon serves, as versions.
    saved,
    served,
    \* Finished rounds the daemon has not handled.
    rounds,
    \* The number of the last request, and of the one that is awaited.
    asked,
    awaited,
    observing,
    \* Messages on their way to and from Sacrum, in order.
    sent,
    answers,
    \* The last accepted sequence and checkout.
    sequence,
    known,
    refused

vars == <<saved, served, rounds, asked, awaited, observing, sent, answers, sequence, known, refused>>

Idle == [active |-> FALSE, sequence |-> 0, root |-> 0]

Observe(last) == [active |-> TRUE, sequence |-> last, root |-> served]

List(number) == [kind |-> "list", number |-> number, root |-> 0]

Report(number, root) == [kind |-> "report", number |-> number, root |-> root]

\* An observation of the connection before can still be under way.
Init ==
    /\ saved = 0
    /\ served = 0
    /\ rounds = 0
    /\ asked = 1
    /\ awaited = 1
    /\ observing \in {Idle, [active |-> TRUE, sequence |-> 0, root |-> 0]}
    /\ sent = <<List(1)>>
    /\ answers = <<>>
    /\ sequence = 0
    /\ known = 0
    /\ refused = FALSE

Discover ==
    /\ saved < MaxChanges
    /\ saved' = saved + 1
    /\ rounds' = rounds + 1
    /\ UNCHANGED <<served, asked, awaited, observing, sent, answers, sequence, known, refused>>

FinishRound(earlier) ==
    /\ rounds > 0
    /\ rounds' = rounds - 1
    /\ served' = saved
    /\ IF earlier /\ ~AskAfterEarlier
       THEN UNCHANGED <<asked, awaited, sent>>
       ELSE /\ asked' = asked + 1
            /\ awaited' = asked + 1
            /\ sent' = Append(sent, List(asked + 1))
    /\ UNCHANGED <<saved, observing, answers, sequence, known, refused>>

Answer ==
    /\ sent /= <<>>
    /\ LET message == Head(sent)
           fresh == message.number > sequence
       IN
           IF message.kind = "list"
           THEN /\ answers' = Append(answers, [number |-> message.number, sequence |-> sequence])
                /\ UNCHANGED <<sequence, known, refused>>
           ELSE /\ sequence' = IF fresh THEN message.number ELSE sequence
                /\ known' = IF fresh THEN message.root ELSE known
                /\ refused' = (refused \/ ~fresh)
                /\ UNCHANGED answers
    /\ sent' = Tail(sent)
    /\ UNCHANGED <<saved, served, rounds, asked, awaited, observing>>

Receive ==
    /\ answers /= <<>>
    /\ LET answer == Head(answers)
           expected == answer.number = awaited
       IN
           /\ awaited' = IF expected THEN None ELSE awaited
           /\ observing' = IF expected /\ ~observing.active
                           THEN Observe(answer.sequence)
                           ELSE observing
    /\ answers' = Tail(answers)
    /\ UNCHANGED <<saved, served, rounds, asked, sent, sequence, known, refused>>

FinishObservation ==
    /\ observing.active
    /\ IF DropWhileAsking /\ awaited /= None
       THEN observing' = Idle /\ UNCHANGED sent
       ELSE IF CheckRoot /\ observing.root /= served
            THEN observing' = Observe(observing.sequence) /\ UNCHANGED sent
            ELSE /\ observing' = Idle
                 /\ sent' = Append(sent, Report(observing.sequence + 1, observing.root))
    /\ UNCHANGED <<saved, served, rounds, asked, awaited, answers, sequence, known, refused>>

Next ==
    \/ Discover
    \/ \E earlier \in BOOLEAN : FinishRound(earlier)
    \/ Answer
    \/ Receive
    \/ FinishObservation

Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ saved \in 0..MaxChanges
    /\ served \in 0..saved
    /\ rounds \in 0..MaxChanges
    /\ awaited \in {None, asked}
    /\ known \in 0..served

Settled == rounds = 0 /\ sent = <<>> /\ answers = <<>> /\ ~observing.active

SettledReportIsCurrent == Settled => sequence > 0 /\ known = saved

NothingRefused == ~refused

====
