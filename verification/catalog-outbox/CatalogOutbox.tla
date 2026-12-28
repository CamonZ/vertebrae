---- MODULE CatalogOutbox ----
(*
 * Offline review delivery and recovery for one daemon (the peer), Sacrum, and
 * another daemon that can delete a chat the peer already knows.
 * README.md maps every action to production code and lists the bounds.
 *
 * An edit is a number that counts the local edits of that entity. It stands
 * for the payload and for the mutation ID, which each edit renews.
 *)
EXTENDS Naturals, FiniteSets

CONSTANTS
    Entities,   \* subset of AllEntities taking part
    Seeded,     \* entities that Sacrum and the peer both hold at the start
    Invalid,    \* entities whose first edit Sacrum refuses
    Deletable,  \* chats the other daemon may delete
    MaxEdits,   \* local edits per entity
    MaxCuts,    \* times the link drops
    MaxCrashes, \* times the daemon dies, with whatever its passes had not saved
    MaxLosses,  \* times the peer loses its cache
    Workers,    \* which passes may run: "locked", "background" or both
    \* Negative controls. Each is TRUE in production.
    Ordered,    \* a child waits for its parents
    Isolated,   \* a refused write is set aside and the pass goes on
    KeepIntent, \* a write without a reply stays queued
    Guarded,    \* Sacrum compares the mutation and the expected revision
    Rechecks    \* a background pass checks that it is current before each write

(* The entities of the two-daemon fixture, and a discussion of the invalid thread. *)
AllEntities == {"main", "thread", "discussion", "invalid", "invalidChat", "known", "orphan",
                "orphanChat", "otherMain", "otherThread", "otherDiscussion"}
Project(e) == IF e \in {"otherMain", "otherThread", "otherDiscussion"} THEN "b" ELSE "a"
Projects == {Project(e) : e \in Entities}
Kind(e) == IF e \in {"thread", "invalid", "orphan", "otherThread"} THEN "thread" ELSE "chat"
Parents(e) ==
    CASE e = "thread" -> {"main"}
      [] e = "invalid" -> {"main"}
      [] e = "discussion" -> {"main", "thread"}
      [] e = "invalidChat" -> {"main", "invalid"}
      [] e = "orphan" -> {"known"}
      [] e = "orphanChat" -> {"known", "orphan"}
      [] e = "otherThread" -> {"otherMain"}
      [] e = "otherDiscussion" -> {"otherMain", "otherThread"}
      [] OTHER -> {}
(* No chain is longer than two, and a discussion names both its ancestors. *)
Family(e) == {e} \cup Parents(e)
Children(e) == {c \in Entities : e \in Parents(c)}

ASSUME /\ Entities \subseteq AllEntities
       /\ \A e \in Entities : Parents(e) \subseteq Entities
       /\ Seeded \cup Invalid \cup Deletable \subseteq Entities
       /\ \A e \in Seeded : Parents(e) \subseteq Seeded

VARIABLES
    up,      \* the link between the peer and Sacrum
    server,  \* Sacrum's rows. rev 0: no row. edit 0: the seeded payload
    disk,    \* the peer's saved catalog. want 0: nothing to deliver
    edits,   \* how many edits the user made to each entity
    asked,   \* projects with an outstanding recovery request
    pass,    \* the pass each worker runs, on its own copy of the catalog
    cuts, crashes, losses

vars == <<up, server, disk, edits, asked, pass, cuts, crashes, losses>>

NoRow == [rev |-> 0, edit |-> 0, dead |-> FALSE]
NoRecord == [rev |-> 0, dead |-> FALSE, want |-> 0, rejected |-> FALSE]
Fresh == [project |-> "", retry |-> FALSE, unread |-> {}, todo |-> {}, mem |-> disk,
          checked |-> FALSE, sent |-> "", reply |-> "", row |-> NoRow, tries |-> 0, stale |-> FALSE]
NoPass == [project |-> ""]
Running(w) == pass[w].project /= ""
(* Edits, events and requested passes hold the catalog lock. The background
   pass takes it only to save, and finds out then that it was overtaken. *)
Locked == "locked" \in Workers /\ Running("locked")

Init ==
    /\ up = TRUE
    /\ server = [e \in Entities |-> IF e \in Seeded THEN [NoRow EXCEPT !.rev = 1] ELSE NoRow]
    /\ disk = [e \in Entities |-> IF e \in Seeded THEN [NoRecord EXCEPT !.rev = 1] ELSE NoRecord]
    /\ edits = [e \in Entities |-> 0]
    /\ asked = {}
    /\ pass = [w \in Workers |-> NoPass]
    /\ cuts = 0 /\ crashes = 0 /\ losses = 0

----
(* entity.rs merge_entry and delivery.rs discard_children *)

Merge(catalog, e, row, acknowledged) ==
    LET old == catalog[e]
        newer == row.rev > old.rev \/ (row.rev = old.rev /\ row.dead /\ ~old.dead)
        clears == \/ newer /\ (acknowledged \/ row.dead \/ row.edit = old.want)
                  \/ ~newer /\ row.rev = old.rev /\ row.edit = old.want
        new == [rev |-> IF newer THEN row.rev ELSE old.rev,
                dead |-> IF newer THEN row.dead ELSE old.dead,
                want |-> IF clears THEN 0 ELSE old.want,
                rejected |-> IF clears THEN FALSE ELSE old.rejected]
        merged == [catalog EXCEPT ![e] = new]
    IN IF row.rev = 0 \/ row.rev < old.rev \/ (old.dead /\ ~row.dead) THEN catalog
       ELSE IF newer /\ row.dead /\ ~old.dead
            THEN [c \in Entities |-> IF c \in Children(e)
                    THEN [merged[c] EXCEPT !.want = 0, !.rejected = FALSE] ELSE merged[c]]
            ELSE merged

RECURSIVE MergeAll(_, _)
MergeAll(catalog, rows) ==
    IF rows = {} THEN catalog
    ELSE LET e == CHOOSE x \in rows : TRUE
         IN MergeAll(Merge(catalog, e, server[e], FALSE), rows \ {e})

----
(* The other daemon and the link *)

Overtake(passes) ==
    [w \in Workers |-> IF w = "background" /\ passes[w].project /= "" /\ disk' /= disk
                      THEN [passes[w] EXCEPT !.stale = TRUE] ELSE passes[w]]

(* Sacrum deletes the rows under a deleted chat in the same transaction. *)
Delete(e) ==
    /\ e \in Deletable
    /\ server[e].rev > 0 /\ ~server[e].dead
    /\ server' = [c \in Entities |->
         IF c \in {e} \cup Children(e) /\ server[c].rev > 0 /\ ~server[c].dead
         THEN [server[c] EXCEPT !.rev = @ + 1, !.dead = TRUE] ELSE server[c]]
    /\ UNCHANGED <<up, disk, edits, asked, pass, cuts, crashes, losses>>

(* What a pass saves when it cannot go on. Each acknowledged write is in mem. A
   recovery needs both reads before it uses either. *)
Partial(w) ==
    IF w = "locked" /\ pass[w].unread /= {} THEN disk
    ELSE IF pass[w].sent /= "" /\ ~KeepIntent
         THEN [pass[w].mem EXCEPT ![pass[w].sent].want = 0] ELSE pass[w].mem

(* Sacrum may have applied the writes in flight. Their replies never arrive. *)
Cut ==
    /\ up /\ cuts < MaxCuts
    /\ up' = FALSE
    /\ cuts' = cuts + 1
    /\ disk' = IF Locked THEN Partial("locked")
               ELSE IF "background" \in Workers /\ Running("background") /\ ~pass["background"].stale
                    THEN Partial("background") ELSE disk
    /\ pass' = [w \in Workers |-> NoPass]
    /\ UNCHANGED <<server, edits, asked, crashes, losses>>

Restore ==
    /\ ~up
    /\ up' = TRUE
    /\ asked' = Projects
    /\ UNCHANGED <<server, disk, edits, pass, cuts, crashes, losses>>

(* A restarted daemon does not recover until it reconnects or is asked to. *)
Crash ==
    /\ \E w \in Workers : Running(w)
    /\ crashes < MaxCrashes
    /\ crashes' = crashes + 1
    /\ pass' = [w \in Workers |-> NoPass]
    /\ asked' = {}
    /\ UNCHANGED <<up, server, disk, edits, cuts, losses>>

(* The peer restarts without its catalog and a client asks it to recover. *)
LoseCache ==
    /\ losses < MaxLosses
    /\ \A w \in Workers : ~Running(w)
    /\ \A e \in Entities : disk[e].want = 0
    /\ losses' = losses + 1
    /\ disk' = [e \in Entities |-> NoRecord]
    /\ asked' = Projects
    /\ UNCHANGED <<up, server, edits, pass, cuts, crashes>>

(* A realtime event for one row, which may be late, repeated or never come. *)
Event(e) ==
    /\ up /\ ~Locked
    /\ disk' = Merge(disk, e, server[e], FALSE)
    /\ disk' /= disk
    /\ pass' = Overtake(pass)
    /\ UNCHANGED <<up, server, edits, asked, cuts, crashes, losses>>

----
(* One pass over one project *)

Pending(catalog, p) ==
    {e \in Entities : Project(e) = p /\ catalog[e].want > 0 /\ ~catalog[e].rejected}

Begin(w, p) ==
    /\ w \in Workers /\ up /\ ~Running(w)
    /\ pass' = [pass EXCEPT ![w] =
         [Fresh EXCEPT !.project = p, !.retry = (w = "locked"), !.unread = {"chat", "thread"}]]

(* A reconnect or a client asks. Only this offers refused writes again. *)
Recover(p) ==
    /\ p \in asked
    /\ Begin("locked", p)
    /\ asked' = asked \ {p}
    /\ UNCHANGED <<up, server, disk, edits, cuts, crashes, losses>>

(* The 15 second worker, which only visits projects it has records of. *)
Background(p) ==
    /\ \E e \in Entities : Project(e) = p /\ disk[e] /= NoRecord
    /\ Begin("background", p)
    /\ UNCHANGED <<up, server, disk, edits, asked, cuts, crashes, losses>>

(* A local edit is saved, and online it is delivered under the same lock. That
   pass does not read first. *)
Edit(e) ==
    /\ ~Locked
    /\ edits[e] < MaxEdits
    /\ \A f \in Family(e) : ~disk[f].dead
    /\ \A p \in Parents(e) : disk[p].rev > 0 \/ disk[p].want > 0
    /\ edits' = [edits EXCEPT ![e] = @ + 1]
    /\ disk' = [disk EXCEPT ![e].want = edits[e] + 1, ![e].rejected = FALSE]
    /\ pass' = Overtake(IF up /\ "locked" \in Workers
                         THEN [pass EXCEPT !["locked"] =
                                [Fresh EXCEPT !.project = Project(e), !.mem = disk',
                                              !.todo = Pending(disk', Project(e))]]
                         ELSE pass)
    /\ UNCHANGED <<up, server, asked, cuts, crashes, losses>>

(* Chats and threads are two reads, and a deletion can fall between them. *)
Read(w, kind) ==
    /\ Running(w) /\ up /\ kind \in pass[w].unread
    /\ LET p == pass[w].project
           rows == {e \in Entities : Project(e) = p /\ Kind(e) = kind}
           merged == MergeAll(pass[w].mem, rows)
           last == pass[w].unread = {kind}
           ready == IF last /\ pass[w].retry
                    THEN [e \in Entities |-> IF Project(e) = p
                            THEN [merged[e] EXCEPT !.rejected = FALSE] ELSE merged[e]]
                    ELSE merged
       IN pass' = [pass EXCEPT ![w].unread = @ \ {kind}, ![w].mem = ready,
                               ![w].todo = IF last THEN Pending(ready, p) ELSE {}]
    /\ UNCHANGED <<up, server, disk, edits, asked, cuts, crashes, losses>>

(* delivery.rs blocked. A discussion needs its thread, a thread its chat. *)
Blocked(mem, e) ==
    \/ \E p \in Parents(e) : mem[p].dead
    \/ \E p \in Parents(e) : Kind(p) /= Kind(e) /\ mem[p].rev = 0 /\ mem[p].want > 0

(* pending_order also sorts entries that do not depend on each other. *)
Turn(w, e) ==
    /\ Running(w) /\ pass[w].unread = {} /\ pass[w].sent = ""
    /\ e \in pass[w].todo
    /\ Ordered => Parents(e) \cap pass[w].todo = {}

Skip(w, e) ==
    /\ Turn(w, e)
    /\ pass[w].mem[e].want = 0 \/ (Ordered /\ Blocked(pass[w].mem, e))
    /\ pass' = [pass EXCEPT ![w].todo = @ \ {e}, ![w].tries = 0]
    /\ UNCHANGED <<up, server, disk, edits, asked, cuts, crashes, losses>>

(* Sacrum's answer to a write, and the row it holds afterwards. This Sacrum
   accepts a child without a parent: the order is the peer's duty. *)
Answer(e, want, rev) ==
    LET row == server[e]
    IN CASE Guarded /\ row.rev > 0 /\ row.edit = want -> <<"accepted", row>>
         [] row.dead -> <<"conflict", row>>
         [] Guarded /\ row.rev /= rev -> <<"conflict", row>>
         [] e \in Invalid /\ want = 1 -> <<"rejected", row>>
         [] \E p \in Parents(e) : server[p].dead -> <<"rejected", row>>
         [] OTHER -> <<"accepted", [rev |-> row.rev + 1, edit |-> want, dead |-> FALSE]>>

(* sync.rs reads the saved catalog again after it learned the revision that the
   next write expects. An edit can still arrive before Sacrum gets the write. *)
Check(w) ==
    /\ w = "background" /\ Rechecks
    /\ Running(w) /\ pass[w].unread = {} /\ pass[w].todo /= {} /\ pass[w].sent = ""
    /\ ~pass[w].checked
    /\ pass' = [pass EXCEPT ![w] = IF @.stale THEN [@ EXCEPT !.todo = {}]
                                              ELSE [@ EXCEPT !.checked = TRUE]]
    /\ UNCHANGED <<up, server, disk, edits, asked, cuts, crashes, losses>>

Write(w, e) ==
    /\ Turn(w, e) /\ up
    /\ w = "background" /\ Rechecks => pass[w].checked
    /\ pass[w].mem[e].want > 0
    /\ Ordered => ~Blocked(pass[w].mem, e)
    /\ LET answer == Answer(e, pass[w].mem[e].want, pass[w].mem[e].rev)
       IN /\ server' = [server EXCEPT ![e] = answer[2]]
          /\ pass' = [pass EXCEPT ![w].sent = e, ![w].reply = answer[1], ![w].row = answer[2],
                                  ![w].checked = FALSE]
    /\ UNCHANGED <<up, disk, edits, asked, cuts, crashes, losses>>

(* delivery.rs apply_outcome *)
Receive(w) ==
    /\ Running(w) /\ up /\ pass[w].sent /= ""
    /\ LET now == pass[w]
           e == now.sent
           next(mem, again) ==
             [now EXCEPT !.mem = mem, !.sent = "", !.reply = "", !.row = NoRow,
                         !.tries = IF again THEN 1 ELSE 0,
                         !.todo = IF again THEN @ ELSE @ \ {e}]
           after ==
             CASE now.reply = "accepted" -> next(Merge(now.mem, e, now.row, TRUE), FALSE)
               [] now.reply = "conflict" -> next(Merge(now.mem, e, now.row, FALSE), now.tries = 0)
               [] now.reply = "rejected" /\ Isolated ->
                    next([now.mem EXCEPT ![e].rejected = TRUE], FALSE)
               [] OTHER -> [next(now.mem, FALSE) EXCEPT !.todo = {}]
       IN pass' = [pass EXCEPT ![w] = after]
    /\ UNCHANGED <<up, server, disk, edits, asked, cuts, crashes, losses>>

(* A background pass that was overtaken drops its results. *)
Finish(w) ==
    /\ Running(w) /\ pass[w].unread = {} /\ pass[w].todo = {} /\ pass[w].sent = ""
    /\ disk' = IF pass[w].stale \/ (w = "background" /\ Locked) THEN disk ELSE pass[w].mem
    /\ pass' = Overtake([pass EXCEPT ![w] = NoPass])
    /\ UNCHANGED <<up, server, edits, asked, cuts, crashes, losses>>

Step(w) ==
    \/ \E k \in {"chat", "thread"} : Read(w, k)
    \/ \E e \in Entities : Skip(w, e) \/ Write(w, e)
    \/ Check(w)
    \/ Receive(w)
    \/ Finish(w)

Next ==
    \/ \E e \in Entities : Edit(e) \/ Delete(e) \/ Event(e)
    \/ Cut \/ Restore \/ Crash \/ LoseCache
    \/ \E p \in Projects : Recover(p) \/ Background(p)
    \/ \E w \in Workers : Step(w)

(*
 * Fairness: the link comes back after every cut, and cuts, crashes and edits
 * are finite. A pass that started takes its next step. A requested recovery
 * runs, and the background worker visits each project again and again. Nothing
 * is assumed about events, deletions, or which of the ready entries goes first.
 *)
Fairness ==
    /\ WF_vars(Restore)
    /\ \A w \in Workers : WF_vars(Step(w))
    /\ \A p \in Projects : SF_vars(Recover(p)) /\ SF_vars(Background(p))

Spec == Init /\ [][Next]_vars /\ Fairness

----
Rows == [rev : 0..(MaxEdits + 2), edit : 0..MaxEdits, dead : BOOLEAN]
Records == [rev : 0..(MaxEdits + 2), dead : BOOLEAN, want : 0..MaxEdits, rejected : BOOLEAN]

TypeOK ==
    /\ up \in BOOLEAN
    /\ server \in [Entities -> Rows]
    /\ disk \in [Entities -> Records]
    /\ asked \subseteq Projects

Gone(e) == \E f \in Family(e) : server[f].dead

(* An edit is still queued, or Sacrum has it, or its chat was deleted. An
   acknowledged edit is no longer queued, so it has to be in Sacrum. *)
NothingLost ==
    \A e \in Entities : edits[e] > 0 =>
        disk[e].want = edits[e] \/ server[e].edit = edits[e] \/ Gone(e)

(* Sacrum never holds a child without its parents. *)
ParentsFirst ==
    \A e \in Entities : server[e].rev > 0 => \A p \in Parents(e) : server[p].rev > 0

(* Lost replies and repeated passes never apply an edit twice. *)
AppliedOnce ==
    \A e \in Entities : ~server[e].dead =>
        server[e].rev <= edits[e] + (IF e \in Seeded THEN 1 ELSE 0)

(* A row Sacrum refused is marked only while its edit is still kept. *)
RefusedIsKept == \A e \in Entities : disk[e].rejected => disk[e].want > 0

(* A deletion in Sacrum is final. *)
DeadStaysDead == [][\A e \in Entities : server[e].dead => server'[e].dead]_vars

Independent == {e \in Entities : Family(e) \cap Invalid = {}}

(* A refused record does not stall anything that does not depend on it. *)
Delivered == <>[](\A e \in Independent : disk[e].want = 0 /\ (edits[e] > 0 => server[e].edit = edits[e] \/ Gone(e)))

(* After the last cut or cache loss the peer agrees with Sacrum. *)
Recovered == <>[](\A e \in Entities : disk[e].rev = server[e].rev /\ disk[e].dead = server[e].dead)
====
