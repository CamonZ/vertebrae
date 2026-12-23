import StreamCursor.Extraction

open CoreModels Aeneas
open Aeneas.Std hiding namespace core alloc
open RustM

namespace stream_cursor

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

theorem reconcile_overflow_always_resnapshots (state : CursorState) :
    reconcile_frame state IncomingFrame.Overflow =
      ok (ReconcileOutcome.Resnapshot ResnapshotReasonCore.BufferOverflow) := by
  rfl

theorem reconcile_epoch_mismatch_always_resnapshots
    (state : CursorState) (epoch seq : U64)
    (hSnap : state.snapshot_applied = true)
    (hNe : epoch ≠ state.epoch) :
    reconcile_frame state (IncomingFrame.Delta epoch seq) =
      ok (ReconcileOutcome.Resnapshot ResnapshotReasonCore.EpochChanged) := by
  unfold reconcile_frame
  have hBne : (epoch != state.epoch) = true := bne_iff_ne.mpr hNe
  simp [hSnap, hBne]

theorem reconcile_duplicate_never_applies
    (state : CursorState) (epoch seq : U64)
    (hSnap : state.snapshot_applied = true)
    (hEq : epoch = state.epoch)
    (hLe : seq ≤ state.seq) :
    reconcile_frame state (IncomingFrame.Delta epoch seq) =
      ok (ReconcileOutcome.Duplicate state) := by
  unfold reconcile_frame
  have hBne : (epoch != state.epoch) = false := by simp [hEq]
  simp [hSnap, hBne, hLe]

theorem reconcile_delta_applied_zero_gaps
    (state : CursorState) (epoch seq : U64) (next : CursorState)
    (hApp : reconcile_frame state (IncomingFrame.Delta epoch seq) =
      ok (ReconcileOutcome.Applied next)) :
    next.epoch = state.epoch ∧ next.seq.val = state.seq.val + 1 := by
  unfold reconcile_frame at hApp
  dsimp only at hApp
  split_ifs at hApp with hSnap hEpoch hLe hMax
  · have h := rustm_ok_inj hApp; cases h
  · have h := rustm_ok_inj hApp; cases h
  · obtain ⟨i, hSat, hRest⟩ := rustm_bind_eq_ok _ _ _ hApp
    split_ifs at hRest with hSeq
    · have hNext := rustm_ok_inj hRest
      cases hNext
      have hEpochEq : epoch = state.epoch := by
        by_contra hNe
        exact hEpoch (bne_iff_ne.mpr hNe)
      refine ⟨hEpochEq, ?_⟩
      simp [core.num.U64.saturating_add, core.num.U64.MAX] at hSat hMax
      have hI := rustm_ok_inj hSat
      subst hI
      subst hSeq
      dsimp only [UScalar.saturating_add]
      simp [U64.rMax] at hMax
      simp only [UScalar.val, BitVec.toNat_ofNat, UScalar.max, UScalarTy.numBits] at hMax ⊢
      have hOne : (1#u64).bv.toNat = 1 := rfl
      rw [hOne]
      omega
    · have h := rustm_ok_inj hRest; cases h
  · obtain ⟨i, _, hRest⟩ := rustm_bind_eq_ok _ _ _ hApp
    split_ifs at hRest <;> (have h := rustm_ok_inj hRest; cases h)
  · have h := rustm_ok_inj hApp; cases h

end stream_cursor
