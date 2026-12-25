import ReviewAnchors.Extraction

open CoreModels Aeneas
open Aeneas.Std hiding namespace core alloc
open RustM

namespace review_anchors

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

private lemma is_valid_range_true {r : AnchorRange}
    (h1 : 1 ≤ r.start_line.val) (h2 : r.start_line.val ≤ r.line.val) :
    is_valid_range r = ok true := by
  unfold is_valid_range
  have hge : r.start_line ≥ 1#u32 := by
    change (1#u32).val ≤ r.start_line.val
    simpa using h1
  have hle : (r.start_line <= r.line) = true := by
    simp [UScalar.le_equiv, h2]
  simp [hge, hle]

private lemma is_valid_range_of_ok_true {r : AnchorRange}
    (h : is_valid_range r = ok true) :
    1 ≤ r.start_line.val ∧ r.start_line.val ≤ r.line.val := by
  unfold is_valid_range at h
  split_ifs at h with hge
  · have hle := rustm_ok_inj h
    have h1 : (1#u32).val ≤ r.start_line.val := hge
    have h2 : r.start_line.val ≤ r.line.val := by simpa [UScalar.le_equiv] using hle
    exact ⟨by simpa using h1, h2⟩
  · have hf := rustm_ok_inj h
    cases hf

private lemma u32_hcast_i64_val (u : Std.U32) :
    (UScalar.hcast .I64 u).val = (u.val : Int) := by
  rw [UScalar.hcast_val_eq]
  have hBound : u.val < 2 ^ 32 := u.hBounds
  change ((u.val : Int).bmod (2 ^ 64)) = (u.val : Int)
  rw [Int.bmod_eq_of_le] <;> omega

private lemma i64_hcast_u32_val (x : Std.I64)
    (hLow : (1 : Int) ≤ x.val) (hHigh : x.val ≤ 2 ^ 32 - 1) :
    ((IScalar.hcast .U32 x).val : Int) = x.val := by
  rw [IScalar.hcast_val_eq]
  change ((x.val % (2 ^ 32 : Int)).toNat : Int) = x.val
  have hMod : x.val % (2 ^ 32 : Int) = x.val := Int.emod_eq_of_lt (by omega) (by omega)
  rw [hMod]
  omega

private lemma u32_cast_u64_val (u : Std.U32) :
    (UScalar.cast .U64 u).val = u.val := by
  have hBound : u.val < 2 ^ 32 := u.hBounds
  change (BitVec.setWidth 64 u.bv).toNat = u.bv.toNat
  rw [BitVec.toNat_setWidth]
  exact Nat.mod_eq_of_lt (by omega)

private lemma i64_saturating_add_val (a b r : Std.I64)
    (h : core.num.I64.saturating_add a b = ok r) :
    r.val = max (-(2 ^ 63) : Int) (min (2 ^ 63 - 1) (a.val + b.val)) := by
  simp only [core.num.I64.saturating_add] at h
  have hr := rustm_ok_inj h
  subst hr
  change (BitVec.ofInt 64 (max (IScalar.min .I64) (min (IScalar.max .I64) (a.val + b.val)))).toInt = _
  have hMin : IScalar.min .I64 = -(2 ^ 63) := by simp [I64.min_eq]
  have hMax : IScalar.max .I64 = 2 ^ 63 - 1 := by simp [I64.max_eq]
  rw [hMin, hMax, BitVec.toInt_ofInt]
  rw [Int.bmod_eq_of_le] <;> omega

private lemma apply_offset_exact
    (range : AnchorRange) (offset : Std.I64) (s e : Std.U32)
    (hMap : apply_offset range offset = ok (RemapOutcome.Mapped s e)) :
    1 ≤ range.start_line.val ∧
    range.start_line.val ≤ range.line.val ∧
    1 ≤ s.val ∧
    s.val ≤ e.val ∧
    (s.val : Int) = (range.start_line.val : Int) + offset.val ∧
    (e.val : Int) = (range.line.val : Int) + offset.val := by
  unfold apply_offset at hMap
  obtain ⟨b, hb, h1⟩ := rustm_bind_eq_ok _ _ _ hMap
  split_ifs at h1 with hValid
  · subst hValid
    have ⟨hR1, hR2⟩ := is_valid_range_of_ok_true hb
    obtain ⟨i, hi, h1b⟩ := rustm_bind_eq_ok _ _ _ h1
    have hiEq : i = UScalar.hcast .I64 range.start_line := rustm_ok_inj hi.symm
    subst hiEq
    obtain ⟨start, hStart, h2⟩ := rustm_bind_eq_ok _ _ _ h1b
    obtain ⟨i1, hi1, h2b⟩ := rustm_bind_eq_ok _ _ _ h2
    have hi1Eq : i1 = UScalar.hcast .I64 range.line := rustm_ok_inj hi1.symm
    subst hi1Eq
    obtain ⟨endv, hEnd, h3⟩ := rustm_bind_eq_ok _ _ _ h2b
    obtain ⟨maxU32, hMax, h3b⟩ := rustm_bind_eq_ok _ _ _ h3
    have hMaxEq : maxU32 = UScalar.hcast .I64 core.num.U32.MAX := rustm_ok_inj hMax.symm
    subst hMaxEq
    split_ifs at h3b with hLt1 hLtS hGtM
    · cases rustm_ok_inj h3b
    · cases rustm_ok_inj h3b
    · cases rustm_ok_inj h3b
    · obtain ⟨i2, hi2, h4⟩ := rustm_bind_eq_ok _ _ _ h3b
      have hi2Eq : i2 = IScalar.hcast .U32 start := rustm_ok_inj hi2.symm
      subst hi2Eq
      obtain ⟨i3, hi3, h5⟩ := rustm_bind_eq_ok _ _ _ h4
      have hi3Eq : i3 = IScalar.hcast .U32 endv := rustm_ok_inj hi3.symm
      subst hi3Eq
      have hRes := rustm_ok_inj h5
      cases hRes
      have hStartVal := i64_saturating_add_val _ _ _ hStart
      have hEndVal := i64_saturating_add_val _ _ _ hEnd
      rw [u32_hcast_i64_val] at hStartVal hEndVal
      have hGe1 : (1 : Int) ≤ start.val := by
        have : ¬ (start.val < (1#i64).val) := hLt1
        have hOne : (1#i64).val = 1 := by decide
        omega
      have hLeSE : start.val ≤ endv.val := by
        have : ¬ (endv.val < start.val) := hLtS
        omega
      have hLeMax : endv.val ≤ 2 ^ 32 - 1 := by
        have : ¬ (endv.val > (UScalar.hcast .I64 core.num.U32.MAX).val) := hGtM
        rw [u32_hcast_i64_val] at this
        have hCoreMax : core.num.U32.MAX.val = 2 ^ 32 - 1 := by decide
        omega
      have hsVal := i64_hcast_u32_val start hGe1 (by omega)
      have heVal := i64_hcast_u32_val endv (by omega) hLeMax
      refine ⟨hR1, hR2, by omega, by omega, by omega, by omega⟩
  · cases rustm_ok_inj h1

/-- Law 1 (Valid 1-indexed bounds & span preservation):
    Whenever `apply_offset` succeeds with `Mapped s e`, `1 ≤ s ≤ e` and
    `e - s = range.line - range.start_line`. -/
theorem apply_offset_valid_bounds
    (range : AnchorRange) (offset : Std.I64) (s e : Std.U32)
    (hMap : apply_offset range offset = ok (RemapOutcome.Mapped s e)) :
    1 ≤ s.val ∧ s.val ≤ e.val ∧
      (e.val : Int) - (s.val : Int) = (range.line.val : Int) - (range.start_line.val : Int) := by
  have ⟨_, _, h1, h2, hs, he⟩ := apply_offset_exact range offset s e hMap
  exact ⟨h1, h2, by omega⟩

/-- Law 1b (Valid 1-indexed bounds for `remap_single_hunk`):
    Whenever `remap_single_hunk` returns `Mapped s e`, `1 ≤ s ≤ e` and span length is preserved. -/
theorem remap_single_hunk_valid_bounds
    (range : AnchorRange) (hunk : DiffHunk) (s e : Std.U32)
    (hMap : remap_single_hunk range hunk = ok (RemapOutcome.Mapped s e)) :
    1 ≤ s.val ∧ s.val ≤ e.val ∧
      (e.val : Int) - (s.val : Int) = (range.line.val : Int) - (range.start_line.val : Int) := by
  unfold remap_single_hunk at hMap
  obtain ⟨b, hb, h1⟩ := rustm_bind_eq_ok _ _ _ hMap
  split_ifs at h1 with hValid
  · subst hValid
    have ⟨hR1, hR2⟩ := is_valid_range_of_ok_true hb
    obtain ⟨hr, _, h2⟩ := rustm_bind_eq_ok _ _ _ h1
    cases hr with
    | Before =>
      simp only [lift, bind_ok] at h2
      obtain ⟨delta, _, h3⟩ := rustm_bind_eq_ok _ _ _ h2
      exact apply_offset_valid_bounds range delta s e h3
    | Overlaps =>
      cases rustm_ok_inj h2
    | After =>
      have hEq := rustm_ok_inj h2
      cases hEq
      exact ⟨hR1, hR2, rfl⟩
  · cases rustm_ok_inj h1

/-- Law 2a (Identity for non-overlapping edits strictly after the range):
    A hunk strictly after a valid range leaves the range unchanged. -/
theorem remap_single_hunk_after_identity
    (range : AnchorRange) (hunk : DiffHunk)
    (hValid1 : 1 ≤ range.start_line.val)
    (hValid2 : range.start_line.val ≤ range.line.val)
    (hAfter :
      (hunk.old_lines = 0#u32 ∧ range.line.val ≤ hunk.old_start.val) ∨
      (hunk.old_lines ≠ 0#u32 ∧ range.line.val < hunk.old_start.val)) :
    remap_single_hunk range hunk = ok (RemapOutcome.Mapped range.start_line range.line) := by
  unfold remap_single_hunk
  rw [is_valid_range_true hValid1 hValid2]
  simp only [bind_ok]
  unfold classify_hunk
  rcases hAfter with ⟨hZero, hGe⟩ | ⟨hNz, hGt⟩
  · have hGeU : hunk.old_start ≥ range.line := hGe
    simp [hZero, hGeU]
  · have hGtU : hunk.old_start > range.line := hGt
    simp [hNz, hGtU]

/-- Law 2b (Monotone order preservation under offset shifts):
    If `r1` sits strictly above `r2` (`r1.line < r2.start_line`), then applying the
    same offset preserves strict ordering `e1 < s2`. -/
theorem apply_offset_monotone
    (r1 r2 : AnchorRange) (offset : Std.I64) (s1 e1 s2 e2 : Std.U32)
    (hOrder : r1.line.val < r2.start_line.val)
    (hMap1 : apply_offset r1 offset = ok (RemapOutcome.Mapped s1 e1))
    (hMap2 : apply_offset r2 offset = ok (RemapOutcome.Mapped s2 e2)) :
    e1.val < s2.val := by
  have ⟨_, _, _, _, _, he1⟩ := apply_offset_exact r1 offset s1 e1 hMap1
  have ⟨_, _, _, _, hs2, _⟩ := apply_offset_exact r2 offset s2 e2 hMap2
  omega

/-- Law 3a (Exact outdated marking on insertion inside a range):
    A pure insertion (`old_lines = 0`) at `start_line ≤ old_start < line` marks
    the range `Outdated`. -/
theorem remap_single_hunk_insertion_inside_outdated
    (range : AnchorRange) (hunk : DiffHunk)
    (hValid1 : 1 ≤ range.start_line.val)
    (hValid2 : range.start_line.val ≤ range.line.val)
    (hIns : hunk.old_lines = 0#u32)
    (hGeStart : range.start_line.val ≤ hunk.old_start.val)
    (hLtEnd : hunk.old_start.val < range.line.val) :
    remap_single_hunk range hunk = ok RemapOutcome.Outdated := by
  unfold remap_single_hunk
  rw [is_valid_range_true hValid1 hValid2]
  simp only [bind_ok]
  unfold classify_hunk
  have hNotAfter : ¬ (hunk.old_start ≥ range.line) := by
    change ¬ (range.line.val ≤ hunk.old_start.val)
    omega
  have hGeS : hunk.old_start ≥ range.start_line := hGeStart
  simp [hIns, hNotAfter, hGeS]

/-- Law 3b (Exact outdated marking on overlapping edit/deletion):
    An edit or deletion (`old_lines > 0`) intersecting `start_line..=line`
    marks the range `Outdated`. -/
theorem remap_single_hunk_edit_overlap_outdated
    (range : AnchorRange) (hunk : DiffHunk)
    (hValid1 : 1 ≤ range.start_line.val)
    (hValid2 : range.start_line.val ≤ range.line.val)
    (hNonZero : hunk.old_lines ≠ 0#u32)
    (hLeEnd : hunk.old_start.val ≤ range.line.val)
    (hOverlap : range.start_line.val < hunk.old_start.val + hunk.old_lines.val) :
    remap_single_hunk range hunk = ok RemapOutcome.Outdated := by
  unfold remap_single_hunk
  rw [is_valid_range_true hValid1 hValid2]
  simp only [bind_ok]
  unfold classify_hunk
  have hNotAfter : ¬ (hunk.old_start > range.line) := by
    change ¬ (range.line.val < hunk.old_start.val)
    omega
  simp only [hNonZero, ↓reduceIte, hNotAfter, lift, bind_ok]
  have hLtNum : hunk.old_start.val + hunk.old_lines.val < 2 ^ 64 := by
    have h1 : hunk.old_start.val < 2 ^ 32 := hunk.old_start.hBounds
    have h2 : hunk.old_lines.val < 2 ^ 32 := hunk.old_lines.hBounds
    omega
  have hAdd :
      UScalar.cast .U64 hunk.old_start + UScalar.cast .U64 hunk.old_lines =
        ok (UScalar.ofNatCore (ty := .U64) (hunk.old_start.val + hunk.old_lines.val) hLtNum) := by
    simp only [HAdd.hAdd, UScalar.add, UScalar.tryMk, UScalar.tryMkOpt, ofOption, u32_cast_u64_val]
    split_ifs with h
    · rfl
    · exfalso
      apply h
      simp [UScalar.check_bounds, UScalarTy.numBits]
      omega
  rw [hAdd]
  simp only [bind_ok]
  have hGt :
      UScalar.ofNatCore (ty := .U64) (hunk.old_start.val + hunk.old_lines.val) hLtNum >
        UScalar.cast .U64 range.start_line := by
    change (UScalar.cast .U64 range.start_line).val <
      (UScalar.ofNatCore (ty := .U64) (hunk.old_start.val + hunk.old_lines.val) hLtNum).val
    rw [u32_cast_u64_val]
    simpa using hOverlap
  simp [hGt]

end review_anchors
