import Replay.Extraction.Funs

open Aeneas Aeneas.Std

namespace replay

theorem page_partition {α : Type} (events : List α) (cursor limit : Aeneas.Std.Usize)
    (valid : cursor.val ≤ events.length) (positive : 0 < limit.val) :
    ∃ start more, page_bounds cursor limit = .ok (start, more) ∧
      start.val ≤ cursor.val ∧
      (cursor.val > 0 → start.val < cursor.val) ∧
      (more = true ↔ start.val > 0) ∧
      ((events.take cursor.val).drop start.val).length = min limit.val cursor.val ∧
      events.take start.val ++ (events.take cursor.val).drop start.val = events.take cursor.val := by
  let start := UScalar.saturating_sub cursor limit
  have offset : start.val = cursor.val - limit.val := by
    have bound : cursor.val - limit.val < 2 ^ UScalarTy.Usize.numBits :=
      lt_of_le_of_lt (Nat.sub_le _ _) cursor.bv.isLt
    change (BitVec.ofNat _ (max 0 (cursor.val - limit.val))).toNat = _
    rw [BitVec.toNat_ofNat, Nat.zero_max, Nat.mod_eq_of_lt bound]

  refine ⟨start, decide (start > 0#usize), ?_, ?_, ?_, ?_, ?_, ?_⟩
  · simp [page_bounds, CoreModels.core.num.Usize.saturating_sub, CoreModels.rust_primitives.arithmetic.saturating_sub_usize, start]
  · omega
  · omega
  · simp [GT.gt]
  · rw [List.length_drop, List.length_take]
    omega
  · have partitioned := List.take_append_drop start.val (events.take cursor.val)
    rwa [List.take_take, Nat.min_eq_left (by omega)] at partitioned

end replay
