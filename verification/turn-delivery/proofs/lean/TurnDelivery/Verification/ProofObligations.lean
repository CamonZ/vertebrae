import TurnDelivery.Extraction.Funs

open CoreModels Aeneas
open Aeneas.Std hiding namespace core alloc
open RustM

namespace turn_delivery

private lemma rustm_ok_inj {α : Type} {a b : α} (h : (ok a : RustM α) = ok b) : a = b := by
  simpa using h

private lemma rustm_bind_eq_ok {α β : Type} (m : RustM α) (f : α → RustM β) (b : β)
    (h : (m >>= f) = ok b) : ∃ a, m = ok a ∧ f a = ok b := by
  cases hm : m with
  | ret a =>
    refine ⟨a, rfl, ?_⟩
    simpa [hm] using h
  | vis e k =>
    rw [hm] at h
    simp at h
  | div =>
    rw [hm] at h
    simp at h

private lemma vec_push_mem {T : Type} (v q : alloc.vec.Vec T) (x : T)
    (h : alloc.vec.Vec.push v x = ok q) : x ∈ q.val := by
  simp only [alloc.vec.Vec.push, rust_primitives.sequence.seq_push] at h
  split_ifs at h with hcap
  · simp at h
    have hq := rustm_ok_inj h
    subst hq
    simp
  · simp [RustM.fail] at h

private lemma vec_index_usize {T : Type} (v : alloc.vec.Vec T) (i : Std.Usize)
    (hi : i.val < v.val.length) :
    alloc.vec.Vec.Insts.CoreOpsIndexIndex.index
      (core.Usize.Insts.CoreSliceIndexSliceIndexSliceT T) v i =
    ok (v.val[i.val]'hi) := by
  let s : Slice T := v
  have hslice : rust_primitives.sequence.seq_to_slice v = ok s := rfl
  simp [alloc.vec.Vec.Insts.CoreOpsIndexIndex.index,
    alloc.vec.Vec.Insts.CoreOpsDerefDerefSlice.deref,
    alloc.vec.Vec.as_slice, hslice,
    core.Slice.Insts.CoreOpsIndexIndex.index,
    core.Usize.Insts.CoreSliceIndexSliceIndexSliceT.get,
    rust_primitives.slice.slice_length,
    rust_primitives.slice.slice_index,
    Slice.len, Slice.index_usize]
  simp [s, hi]

/-- Postcondition of `pop_queue_head_loop`: appending elements `queue[i..]` onto
    `tail` yields a vector whose underlying list is `tail.val ++ queue.val.drop i.val`. -/
theorem pop_queue_head_loop_spec
    (queue tail : alloc.vec.Vec Std.U64)
    (i : Std.Usize)
    (hi : i.val ≤ queue.val.length)
    (hcap : tail.val.length + (queue.val.length - i.val) ≤ Usize.max) :
    ∃ res, pop_queue_head_loop queue tail i = ok res ∧
      res.val = tail.val ++ queue.val.drop i.val := by
  unfold pop_queue_head_loop
  induction hk : queue.val.length - i.val generalizing tail i with
  | zero =>
    have heq : i.val = queue.val.length := by omega
    rw [loop]
    unfold pop_queue_head_loop.body
    simp [alloc.vec.Vec.len, rust_primitives.sequence.seq_len]
    split_ifs with hlt
    · have : i.val < queue.val.length := by
        simpa [Slice.len] using hlt
      omega
    · refine ⟨tail, ?_, ?_⟩
      · simp
      · simp [heq]
  | succ n ih =>
    have hlt : i.val < queue.val.length := by omega
    rw [loop]
    unfold pop_queue_head_loop.body
    simp [alloc.vec.Vec.len, rust_primitives.sequence.seq_len, hlt]
    rw [vec_index_usize queue i hlt]
    have hpush_lt : tail.val.length < Usize.max := by omega
    have hpush_len : (tail.val ++ [queue.val[i.val]'hlt]).length ≤ Usize.max := by
      simp
      omega
    let tail1 : alloc.vec.Vec Std.U64 := Slice.from (tail.val ++ [queue.val[i.val]'hlt]) hpush_len
    have hpush :
        alloc.vec.Vec.push tail (queue.val[i.val]'hlt) = ok tail1 := by
      simp [alloc.vec.Vec.push, rust_primitives.sequence.seq_push, hpush_lt, tail1]
    simp [hpush]
    have hadd_lt : i.val + 1 < 2 ^ System.Platform.numBits := by
      have hprop := queue.property
      have hpos : 0 < 2 ^ System.Platform.numBits := Nat.two_pow_pos _
      simp [Usize.max, Usize.numBits] at hprop
      omega
    obtain ⟨i3, hadd, hi3⟩ :
        ∃ i3, i + 1#usize = ok i3 ∧ i3.val = i.val + 1 := by
      refine ⟨UScalar.ofNatCore (i.val + 1) hadd_lt, ?_, rfl⟩
      simp [HAdd.hAdd, UScalar.add, UScalar.tryMk, UScalar.tryMkOpt, hadd_lt]
    simp [hadd]
    have htail1 : tail1.val = tail.val ++ [queue.val[i.val]'hlt] := by
      simp [tail1]
    obtain ⟨res, hres, hval⟩ :=
      ih tail1 i3 (by omega) (by rw [htail1, List.length_append]; simp; omega) (by omega)
    refine ⟨res, ?_, ?_⟩
    · simpa [pop_queue_head_loop.body, alloc.vec.Vec.len, rust_primitives.sequence.seq_len] using hres
    · rw [hval, htail1, List.append_assoc, hi3]
      congr 1
      rw [List.singleton_append]
      exact (List.drop_eq_getElem_cons hlt).symm

/-- FIFO postcondition of `pop_queue_head` on any non-empty queue: returns the
    exact head element (`queue.val[0]`) and preserves the remaining tail in order. -/
theorem pop_queue_head_cons
    (queue : alloc.vec.Vec Std.U64)
    (head : Std.U64)
    (rest : List Std.U64)
    (hq : queue.val = head :: rest) :
    ∃ tail, pop_queue_head queue = ok (core.option.Option.Some head, tail) ∧
      tail.val = rest := by
  unfold pop_queue_head
  have hne : decide (Slice.len queue = 0#usize) = false := by
    simp [Slice.len, hq]
  simp [alloc.vec.Vec.is_empty, rust_primitives.sequence.seq_len, hne]
  have hlt0 : (0#usize).val < queue.val.length := by simp [hq]
  rw [vec_index_usize queue 0#usize hlt0]
  have hhead : queue.val[(0#usize).val]'hlt0 = head := by simp [hq]
  rw [hhead]
  let empty_vec : alloc.vec.Vec Std.U64 := Slice.new Std.U64
  have hnew : alloc.vec.Vec.new Std.U64 = ok empty_vec := by
    simp [alloc.vec.Vec.new, rust_primitives.sequence.seq_empty, empty_vec]
  simp [hnew]
  have hnil : empty_vec.val = [] := rfl
  obtain ⟨tail, hloop, hval⟩ :=
    pop_queue_head_loop_spec queue empty_vec 1#usize
      (by simp [hq]) (by have := queue.property; rw [hnil]; simp; omega)
  rw [hloop]
  refine ⟨tail, by simp, ?_⟩
  rw [hval, hnil]
  simp [hq]

/-- `try_drain_core` never drops any queued `request_id`: every `id` in
    `state.queue` is either dispatched as `next_state.active` or retained in
    `next_state.queue`. -/
theorem try_drain_core_no_drop
    (state next_state : CoreState)
    (dispatched : core.option.Option Std.U64)
    (id : Std.U64)
    (hin : id ∈ state.queue.val)
    (hdrain : try_drain_core state = ok (next_state, dispatched)) :
    (dispatched = core.option.Option.Some id ∧ next_state.active = core.option.Option.Some id) ∨
      id ∈ next_state.queue.val := by
  unfold try_drain_core at hdrain
  cases hact : state.active with
  | some a =>
    simp [hact, core.option.Option.is_some] at hdrain
    obtain ⟨rfl, rfl⟩ := hdrain
    exact Or.inr hin
  | none =>
    simp [hact, core.option.Option.is_some] at hdrain
    cases hp : state.queue_paused with
    | true =>
      simp [hp] at hdrain
      obtain ⟨rfl, rfl⟩ := hdrain
      exact Or.inr hin
    | false =>
      simp [hp] at hdrain
      obtain ⟨s, hderef, hdrain⟩ := rustm_bind_eq_ok _ _ _ hdrain
      obtain ⟨b, hunc, hdrain⟩ := rustm_bind_eq_ok _ _ _ hdrain
      cases b with
      | true =>
        simp at hdrain
        obtain ⟨rfl, rfl⟩ := hdrain
        exact Or.inr hin
      | false =>
        simp at hdrain
        cases hq : state.queue.val with
        | nil =>
          rw [hq] at hin
          cases hin
        | cons head rest =>
          obtain ⟨tail, hpop, htail⟩ := pop_queue_head_cons state.queue head rest hq
          rw [hpop] at hdrain
          simp at hdrain
          obtain ⟨v, _, hdrain⟩ := rustm_bind_eq_ok _ _ _ hdrain
          obtain ⟨hist, _, hdrain⟩ := rustm_bind_eq_ok _ _ _ hdrain
          simp at hdrain
          obtain ⟨rfl, rfl⟩ := hdrain
          rw [hq] at hin
          rcases List.mem_cons.mp hin with rfl | hmem
          · exact Or.inl ⟨rfl, rfl⟩
          · exact Or.inr (by simpa [htail] using hmem)

/-- Submitting an already-seen `request_id` is deduplicated without
    re-dispatching or mutating `dispatched_history` (DispatchedAtMostOnce). -/
theorem dispatched_at_most_once
    (state : CoreState)
    (id : Std.U64)
    (s : Slice CoreLedgerEntry)
    (hs : alloc.vec.Vec.Insts.CoreOpsDerefDerefSlice.deref state.ledger = ok s)
    (hseen : ledger_contains s id = ok true) :
    core_step state (CoreEvent.Submit id) =
      ok {
        next_state := state,
        dispatched := core.option.Option.None,
        enqueued := core.option.Option.None,
        deduplicated := true,
        paused_uncertain := false,
        discarded := false
      } := by
  unfold core_step
  simp [hs, hseen]

/-- A fresh `request_id` is never silently dropped: `core_step` records it as
    enqueued (`enqueued = some id`, `deduplicated = false`) and either
    dispatches it immediately as `next_state.active` or retains it in
    `next_state.queue` (NoSilentDrop). -/
theorem no_silent_drop
    (state : CoreState)
    (id : Std.U64)
    (s : Slice CoreLedgerEntry)
    (v : alloc.vec.Vec CoreLedgerEntry)
    (q1 : alloc.vec.Vec Std.U64)
    (next_state : CoreState)
    (dispatched : core.option.Option Std.U64)
    (hs : alloc.vec.Vec.Insts.CoreOpsDerefDerefSlice.deref state.ledger = ok s)
    (hfresh : ledger_contains s id = ok false)
    (hup : upsert_ledger state.ledger id CoreAttemptStatus.Queued = ok v)
    (hpush : alloc.vec.Vec.push state.queue id = ok q1)
    (hdrain : try_drain_core { state with queue := q1, ledger := v } = ok (next_state, dispatched)) :
    core_step state (CoreEvent.Submit id) =
      ok {
        next_state := next_state,
        dispatched := dispatched,
        enqueued := core.option.Option.Some id,
        deduplicated := false,
        paused_uncertain := false,
        discarded := false
      } ∧
      ((dispatched = core.option.Option.Some id ∧ next_state.active = core.option.Option.Some id) ∨
        id ∈ next_state.queue.val) := by
  have hmem : id ∈ q1.val := vec_push_mem state.queue q1 id hpush
  refine ⟨?_, try_drain_core_no_drop { state with queue := q1, ledger := v } next_state dispatched id hmem hdrain⟩
  unfold core_step
  simp [hs, hfresh, hup, hpush, hdrain]

/-- When the active turn completes successfully and the queue is unpaused with no
    uncertain attempt, the exact FIFO head (`head_id`) of an arbitrary-length
    queue (`head_id :: rest`) is dispatched next and the remaining tail (`rest`)
    is preserved in order (Strict FIFO order). -/
theorem strict_fifo_queue_order
    (state : CoreState)
    (ended_id head_id : Std.U64)
    (rest : List Std.U64)
    (v1 v2 : alloc.vec.Vec CoreLedgerEntry)
    (s : Slice CoreLedgerEntry)
    (hist : alloc.vec.Vec Std.U64)
    (hactive : state.active = core.option.Option.Some ended_id)
    (hunpaused : state.queue_paused = false)
    (hqueue : state.queue.val = head_id :: rest)
    (hup1 : upsert_ledger state.ledger ended_id CoreAttemptStatus.Completed = ok v1)
    (hs : alloc.vec.Vec.Insts.CoreOpsDerefDerefSlice.deref v1 = ok s)
    (hno_unc : has_uncertain s = ok false)
    (hup2 : upsert_ledger v1 head_id CoreAttemptStatus.Dispatched = ok v2)
    (hpush : alloc.vec.Vec.push state.dispatched_history head_id = ok hist) :
    ∃ tail, tail.val = rest ∧
      core_step state (CoreEvent.TurnEnded ended_id CoreOutcome.Succeeded) =
        ok {
          next_state := {
            state with
            active := core.option.Option.Some head_id,
            active_confirmed := false,
            queue := tail,
            ledger := v2,
            dispatched_history := hist
          },
          dispatched := core.option.Option.Some head_id,
          enqueued := core.option.Option.None,
          deduplicated := false,
          paused_uncertain := false,
          discarded := false
        } := by
  obtain ⟨tail, hpop, htail⟩ := pop_queue_head_cons state.queue head_id rest hqueue
  refine ⟨tail, htail, ?_⟩
  unfold core_step try_drain_core
  simp [hactive, hunpaused, hup1, hs, hno_unc, hpop, hup2, hpush, core.option.Option.is_some]

/-- A provider crash while an attempt is `Dispatched` (unconfirmed) pauses the
    queue as `Uncertain` and never auto-retries. -/
theorem crash_never_auto_retries
    (state : CoreState)
    (active_id : Std.U64)
    (v : alloc.vec.Vec CoreLedgerEntry)
    (hactive : state.active = core.option.Option.Some active_id)
    (hunconfirmed : state.active_confirmed = false)
    (hup : upsert_ledger state.ledger active_id CoreAttemptStatus.Uncertain = ok v) :
    core_step state CoreEvent.ProviderCrashed =
      ok {
        next_state := {
          state with
          queue_paused := true,
          active := core.option.Option.None,
          ledger := v
        },
        dispatched := core.option.Option.None,
        enqueued := core.option.Option.None,
        deduplicated := false,
        paused_uncertain := true,
        discarded := false
      } := by
  unfold core_step
  simp [hactive, hunconfirmed, hup]

theorem live_owner_prevents_recovery (owner : Std.U64) :
    can_open_delivery (.Some owner) = ok false := by
  simp [can_open_delivery, core.option.Option.is_none, core.option.Option.is_some]

theorem completed_survives_recovery :
    recover_status .Completed = ok .Completed := by rfl

theorem exclusive_owner (current : core.option.Option Std.U64) (a b : Std.U64)
    (ha : owns_delivery current a = ok true)
    (hb : owns_delivery current b = ok true) : a = b := by
  cases current <;> simp [owns_delivery] at ha hb
  exact ha.symm.trans hb

theorem stale_owner_denied (owner stale : Std.U64) (h : owner ≠ stale) :
    owns_delivery (.Some owner) stale = ok false := by
  simp [owns_delivery, h]

end turn_delivery
