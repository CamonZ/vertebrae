----------------------- MODULE ReviewStoryGeneration -----------------------
EXTENDS Integers, FiniteSets

CONSTANTS
  MaxHeads,
  MaxParts,
  CheckHeadOnCompose

VARIABLES
  phase,
  current_head,
  gen_head,
  total_parts,
  parts_done,
  parts_head,
  cached_head,
  cached_parts_head

vars == <<phase, current_head, gen_head, total_parts, parts_done,
          parts_head, cached_head, cached_parts_head>>

Phases == {"Idle", "Partitioned", "WritingParts", "Composing", "Cached", "Cancelled"}

Init ==
  /\ phase = "Idle"
  /\ current_head = 1
  /\ gen_head = 0
  /\ total_parts = 0
  /\ parts_done = 0
  /\ parts_head = 0
  /\ cached_head = 0
  /\ cached_parts_head = 0

Partition ==
  /\ phase \in {"Idle", "Cached", "Cancelled"}
  /\ \E k \in 1..MaxParts :
       /\ phase' = "Partitioned"
       /\ gen_head' = current_head
       /\ total_parts' = k
       /\ parts_done' = 0
       /\ parts_head' = 0
  /\ UNCHANGED <<current_head, cached_head, cached_parts_head>>

StartWriting ==
  /\ phase = "Partitioned"
  /\ phase' = "WritingParts"
  /\ UNCHANGED <<current_head, gen_head, total_parts, parts_done, parts_head, cached_head, cached_parts_head>>

CompletePart ==
  /\ phase = "WritingParts"
  /\ parts_done < total_parts
  /\ parts_done' = parts_done + 1
  /\ parts_head' = gen_head
  /\ UNCHANGED <<phase, current_head, gen_head, total_parts, cached_head, cached_parts_head>>

StartComposing ==
  /\ phase = "WritingParts"
  /\ parts_done = total_parts
  /\ parts_head = gen_head
  /\ (CheckHeadOnCompose => gen_head = current_head)
  /\ phase' = "Composing"
  /\ UNCHANGED <<current_head, gen_head, total_parts, parts_done, parts_head, cached_head, cached_parts_head>>

FinishComposing ==
  /\ phase = "Composing"
  /\ parts_head = gen_head
  /\ (CheckHeadOnCompose => gen_head = current_head)
  /\ phase' = "Cached"
  /\ cached_head' = current_head
  /\ cached_parts_head' = parts_head
  /\ UNCHANGED <<current_head, gen_head, total_parts, parts_done, parts_head>>

PushNewHead ==
  /\ current_head < MaxHeads
  /\ current_head' = current_head + 1
  /\ UNCHANGED <<phase, gen_head, total_parts, parts_done, parts_head, cached_head, cached_parts_head>>

AbortStale ==
  /\ phase \in {"Partitioned", "WritingParts", "Composing"}
  /\ gen_head /= current_head
  /\ phase' = "Cancelled"
  /\ gen_head' = 0
  /\ total_parts' = 0
  /\ parts_done' = 0
  /\ parts_head' = 0
  /\ UNCHANGED <<current_head, cached_head, cached_parts_head>>

Next ==
  \/ Partition
  \/ StartWriting
  \/ CompletePart
  \/ StartComposing
  \/ FinishComposing
  \/ PushNewHead
  \/ AbortStale

TypeOK ==
  /\ phase \in Phases
  /\ current_head \in 1..MaxHeads
  /\ gen_head \in 0..MaxHeads
  /\ total_parts \in 0..MaxParts
  /\ parts_done \in 0..MaxParts
  /\ parts_head \in 0..MaxHeads
  /\ cached_head \in 0..MaxHeads
  /\ cached_parts_head \in 0..MaxHeads

\* Parts from head_sha_1 never compose into a story cached for head_sha_2.
NoCrossHeadComposition ==
  /\ (cached_head > 0) => (cached_parts_head = cached_head)
  /\ (phase = "Composing") => (parts_head = gen_head)

\* Part progress never exceeds the partitioned total.
BoundedParts ==
  parts_done <= total_parts

=============================================================================
