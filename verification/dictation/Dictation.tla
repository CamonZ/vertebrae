---- MODULE Dictation ----
(*
 * Two dictation sessions and two chat drafts. README.md maps the actions to
 * the code. The drafts belong to the chat composer: what it commits and sends
 * here is the contract that the session events let it keep.
 *
 * Broken turns off one guard, for the negative controls.
 *)
EXTENDS Naturals, FiniteSets

CONSTANTS Sessions, Drafts, Broken

VARIABLES
    phase,      \* how far each session got
    capturing,  \* sessions whose microphone is open
    origin,     \* the draft each session was started from
    selected,   \* the draft on screen
    reported,   \* engine callbacks that arrived
    shown,      \* the last preview of each session
    commits,    \* how often each session wrote its transcript to each draft
    sent,       \* how often each draft was sent
    asked       \* how often the user asked to send it

vars == <<phase, capturing, origin, selected, reported, shown, commits, sent, asked>>

Previews == {"preview 1", "preview 2"}
Revision(c) == IF c = "preview 1" THEN 1 ELSE 2
\* The engine may repeat its transcript.
Callbacks == Previews \cup {"final", "final again"}
Ended == {"done", "cancelled", "failed"}
Live == {"recording", "transcribing"}
Active == Live \cup {"starting"}

Init ==
    /\ phase = [s \in Sessions |-> "new"]
    /\ capturing = {}
    /\ origin = [s \in Sessions |-> "none"]
    /\ selected \in Drafts
    /\ reported = {}
    /\ shown = [s \in Sessions |-> 0]
    /\ commits = [s \in Sessions |-> [d \in Drafts |-> 0]]
    /\ sent = [d \in Drafts |-> 0]
    /\ asked = [d \in Drafts |-> 0]

TypeOK ==
    /\ phase \in [Sessions -> {"new"} \cup Active \cup Ended]
    /\ capturing \subseteq Sessions
    /\ origin \in [Sessions -> Drafts \cup {"none"}]
    /\ selected \in Drafts
    /\ reported \subseteq Sessions \X Callbacks
    /\ shown \in [Sessions -> 0..2]
    /\ commits \in [Sessions -> [Drafts -> 0..2]]

To(s, p) == phase' = [phase EXCEPT ![s] = p]

Select(d) ==
    /\ selected # d
    /\ selected' = d
    /\ UNCHANGED <<phase, capturing, origin, reported, shown, commits, sent, asked>>

\* The user presses Send in the draft on screen.
Send(d) ==
    /\ d = selected
    /\ asked[d] = 0
    /\ asked' = [asked EXCEPT ![d] = 1]
    /\ sent' = [sent EXCEPT ![d] = @ + 1]
    /\ UNCHANGED <<phase, capturing, origin, selected, reported, shown, commits>>

Start(s) ==
    /\ phase[s] = "new"
    /\ Broken = "overlap" \/ \A t \in Sessions : phase[t] \notin Active
    /\ To(s, "starting")
    /\ origin' = [origin EXCEPT ![s] = selected]
    /\ UNCHANGED <<capturing, selected, reported, shown, commits, sent, asked>>

Open(s) ==
    /\ phase[s] = "starting"
    /\ Broken = "overlap" \/ capturing = {}
    /\ To(s, "recording")
    /\ capturing' = capturing \cup {s}
    /\ UNCHANGED <<origin, selected, reported, shown, commits, sent, asked>>

\* Denied, no device, no engine, a lost device, a full queue or an engine error.
Fail(s) ==
    /\ phase[s] \in Active
    /\ To(s, "failed")
    /\ UNCHANGED <<capturing, origin, selected, reported, shown, commits, sent, asked>>

Stop(s) ==
    /\ phase[s] \in {"starting", "recording"}
    /\ To(s, IF phase[s] = "starting" THEN "cancelled" ELSE "transcribing")
    /\ UNCHANGED <<capturing, origin, selected, reported, shown, commits, sent, asked>>

Cancel(s) ==
    /\ phase[s] \in Active
    /\ To(s, "cancelled")
    /\ UNCHANGED <<capturing, origin, selected, reported, shown, commits, sent, asked>>

Release(s) ==
    /\ s \in capturing
    /\ phase[s] # "recording"
    /\ ~(Broken = "leak" /\ phase[s] = "cancelled")
    /\ capturing' = capturing \ {s}
    /\ UNCHANGED <<phase, origin, selected, reported, shown, commits, sent, asked>>

Commit(s) ==
    LET draft == IF Broken = "draft" THEN selected ELSE origin[s]
    IN  /\ commits' = [commits EXCEPT ![s][draft] = @ + 1]
        /\ sent' = IF Broken = "send" THEN [sent EXCEPT ![draft] = @ + 1] ELSE sent

(*
 * A callback arrives, in any order and as late as after another session began.
 * An abandoned engine may still report. Without a stop there is no transcript.
 *)
Report(s, c) ==
    /\ phase[s] \in Live \cup Ended
    /\ c \in {"final", "final again"} => phase[s] # "recording"
    /\ <<s, c>> \notin reported
    /\ reported' = reported \cup {<<s, c>>}
    /\ IF c \in Previews
       THEN /\ shown' = IF (phase[s] \in Live /\ Revision(c) > shown[s]) \/ Broken = "preview"
                        THEN [shown EXCEPT ![s] = Revision(c)] ELSE shown
            /\ UNCHANGED <<phase, commits, sent>>
       ELSE /\ IF phase[s] = "transcribing" \/ Broken = "late"
               THEN To(s, "done") /\ Commit(s)
               ELSE UNCHANGED <<phase, commits, sent>>
            /\ UNCHANGED shown
    /\ UNCHANGED <<capturing, origin, selected, asked>>

Next ==
    \/ \E d \in Drafts : Select(d) \/ Send(d)
    \/ \E s \in Sessions :
        \/ Start(s) \/ Open(s) \/ Fail(s) \/ Stop(s) \/ Cancel(s) \/ Release(s)
        \/ \E c \in Callbacks : Report(s, c)

(*
 * The user answers the access prompt and the device then opens or fails, the
 * microphone can be closed, and an engine told to finish reports a transcript.
 * Nothing makes the user stop a recording.
 *)
Fairness ==
    \A s \in Sessions :
        /\ WF_vars(phase[s] = "starting" /\ (Open(s) \/ Fail(s)))
        /\ WF_vars(Release(s))
        /\ WF_vars(Report(s, "final"))

Spec == Init /\ [][Next]_vars /\ Fairness
Unfair == Init /\ [][Next]_vars

ExclusiveCapture == Cardinality(capturing) <= 1

CommittedOnceToOrigin ==
    \A s \in Sessions, d \in Drafts :
        commits[s][d] <= IF d = origin[s] /\ phase[s] = "done" THEN 1 ELSE 0

OnlyTheUserSends == sent = asked

NoStaleWrites ==
    [][\A s \in Sessions :
        /\ phase[s] \in Ended =>
            phase'[s] = phase[s] /\ shown'[s] = shown[s] /\ commits'[s] = commits[s]
        /\ shown'[s] >= shown[s]]_vars

MicrophoneReleased ==
    \A s \in Sessions : phase[s] \in Ended \cup {"transcribing"} ~> s \notin capturing

StoppedSessionEnds ==
    \A s \in Sessions : phase[s] = "transcribing" ~> phase[s] \in Ended

StartResolves ==
    \A s \in Sessions : phase[s] = "starting" ~> phase[s] # "starting"
====
