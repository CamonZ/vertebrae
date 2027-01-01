---- MODULE RunNavigation ----
(* One run pane moving between two runs and their step visits while the logs
   it scrolls to are still loading. README.md maps each action to the
   TypeScript that performs it. *)
EXTENDS Naturals, Sequences
CONSTANTS Runs, MaxTrail,
          Replace, \* moving on drops a scroll request that is still loading
          Exact    \* Back restores the visit as well as the run
VARIABLES run, visit, at, trail, low, reading, want, path, owed
vars == <<run, visit, at, trail, low, reading, want, path, owed>>

\* Visits 1 to 4 of every run, oldest first. Visit 3 wrote no logs.
Logged == {1, 2, 4}
\* low is the oldest visit whose logs are loaded, 5 before the first page.
Older(l) == IF l = 5 THEN 4 ELSE IF l = 4 THEN 2 ELSE 1
\* Logs load from the newest back, so the oldest loaded visit may lack its start.
Whole(v, l) == v \in Logged /\ v >= l /\ (v > l \/ l = 1)
Missing(v, l) == v <= 4 /\ v \notin Logged /\ \E u \in Logged : u < v /\ u >= l

\* A position is 0 at the tail, v at the heading of visit v, v + 4 at one of its
\* messages. want is the position still being loaded, 0 for none.
Positions == {0} \cup Logged \cup {v + 4 : v \in Logged}
\* A message can be shown once loaded, a heading once nothing can precede it.
Ready(p, l) == IF p > 4 THEN p - 4 >= l ELSE Whole(p, l)
Init == /\ run = 1 /\ visit = 0 /\ at = 0 /\ trail = <<>> /\ low = 5
        /\ reading = TRUE /\ want = 0 /\ path = <<<<1, 0>>>> /\ owed = 0

\* Answer request w from the loaded logs, or ask for older ones.
Answer(w, l, here, busy) ==
  LET open == w # 0 /\ ~Ready(w, l) /\ ~Missing(w, l)
  IN /\ at' = (IF w # 0 /\ Ready(w, l) THEN w ELSE here)
     /\ want' = (IF open THEN w ELSE 0)
     /\ reading' = (busy \/ open)

\* A pane showing another run loads its logs from the newest again.
Show(r, w, here) ==
  IF r # run THEN low' = 5 /\ reading' = TRUE /\ at' = 0 /\ want' = w
  ELSE low' = low /\ Answer(w, low, here, reading)

Go(r, v) == /\ Len(trail) < MaxTrail /\ <<r, v>> # <<run, visit>>
            /\ run' = r /\ visit' = v
            /\ trail' = Append(trail, <<run, visit, at>>) /\ path' = Append(path, <<r, v>>)
            /\ owed' = (IF v \in Logged THEN v ELSE IF r = run THEN at ELSE 0)
            /\ Show(r, IF v = 0 /\ ~Replace THEN want ELSE v, at)

Back == /\ Len(trail) > 0
        /\ LET stop == trail[Len(trail)]
           IN /\ run' = stop[1] /\ visit' = (IF Exact THEN stop[2] ELSE 0) /\ owed' = stop[3]
              /\ Show(stop[1], stop[3], IF stop[3] = 0 THEN 0 ELSE at)
        /\ trail' = SubSeq(trail, 1, Len(trail) - 1) /\ path' = SubSeq(path, 1, Len(path) - 1)

Page == /\ reading /\ low' = Older(low) /\ Answer(want, Older(low), at, FALSE)
        /\ UNCHANGED <<run, visit, trail, path, owed>>

\* The reader scrolls by hand to somewhere that is loaded.
Scroll(p) == /\ (IF p > 4 THEN p - 4 ELSE p) >= low /\ at' = p /\ owed' = p /\ want' = 0
             /\ UNCHANGED <<run, visit, trail, low, reading, path>>

\* A reconnect reads the newest page again.
Reconnect == ~reading /\ UNCHANGED vars

Next == \/ \E r \in 1..Runs, v \in 0..4 : Go(r, v)
        \/ Back \/ Page \/ Reconnect \/ \E p \in Positions \ {0} : Scroll(p)

TypeOK == /\ run \in 1..Runs /\ visit \in 0..4 /\ at \in Positions
          /\ low \in 1..5 /\ want \in 0..8 /\ Len(trail) <= MaxTrail
\* The pane shows the place chosen last, and each Back leads to the one before.
Selected == /\ path[Len(path)] = <<run, visit>> /\ Len(path) = Len(trail) + 1
            /\ \A i \in 1..Len(trail) : <<trail[i][1], trail[i][2]>> = path[i]
\* Once nothing loads, the reader is at the chosen visit, or where they were.
Landed == ~reading => at = owed
====
