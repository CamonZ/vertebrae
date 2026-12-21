---- MODULE HistoryWindow ----
EXTENDS Naturals, Sequences
CONSTANTS Pages, Width, Cache, Guard
VARIABLES window, back, depth, pending, retired, revision, installed
varsKey == <<revision, installed, retired>>
Latest == [i \in 1..Width |-> i]
Cursors(d) == [i \in 1..(IF d < Cache THEN d ELSE Cache) |-> d + 1 - i]

Init == /\ window = Latest /\ back = <<>> /\ depth = 0 /\ pending = 0
        /\ retired = 0 /\ revision = 1 /\ installed = 1

Request == /\ pending = 0
           /\ \/ /\ window[Width] < Pages /\ pending' = window[Width] + 1
              \/ /\ depth > 0 /\ pending' = (IF Len(back) > 0 THEN Head(back) ELSE depth)
           /\ UNCHANGED <<window, back, depth, revision, installed, retired>>

Older == /\ pending > window[Width]
         /\ window' = Append(Tail(window), pending)
         /\ back' = SubSeq(<<Head(window)>> \o back, 1, IF Len(back) < Cache THEN Len(back)+1 ELSE Cache)
         /\ depth' = depth + 1

Newer == /\ pending > 0 /\ pending < window[1]
         /\ window' = <<pending>> \o SubSeq(window, 1, Width-1)
         /\ back' = (IF Len(back) > 0 THEN Tail(back) ELSE Cursors(depth-1))
         /\ depth' = depth - 1

Commit == /\ (Older \/ Newer) /\ pending' = 0 /\ UNCHANGED varsKey

Fail == /\ pending # 0 /\ pending' = 0
        /\ UNCHANGED <<window, back, depth, revision, installed, retired>>

Reset == /\ revision < 3 /\ revision' = revision + 1
         /\ installed' = revision' /\ window' = Latest /\ back' = <<>> /\ depth' = 0
         /\ retired' = (IF pending # 0 THEN revision ELSE retired) /\ pending' = 0

Late == /\ retired # 0 /\ retired' = 0
        /\ installed' = (IF Guard THEN installed ELSE retired)
        /\ UNCHANGED <<window, back, depth, revision, pending>>

Next == Request \/ Commit \/ Fail \/ Reset \/ Late
TypeOK == /\ revision \in 1..3 /\ pending \in 0..Pages /\ retired \in 0..3
          /\ installed \in 1..3 /\ Len(window) = Width /\ depth \in 0..(Pages-Width)
          /\ Len(back) <= Cache /\ Len(back) <= depth
Contiguous == /\ \A i \in 1..Width : window[i] = depth + i
              /\ \A i \in 1..Len(back) : back[i] = depth + 1 - i
Fresh == installed = revision
====
