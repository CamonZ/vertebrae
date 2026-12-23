import CatalogSync.Extraction

open CoreModels Aeneas
open Aeneas.Std hiding namespace core alloc
open RustM

namespace catalog_sync

private lemma rustm_ok_inj {α : Type} {a b : α} (h : (ok a : RustM α) = ok b) : a = b := by
  simpa using h

theorem merge_entry_tombstone_monotonic_local
    (l r m : CatalogEntryCore)
    (hDel : l.deleted = true)
    (hMerge : merge_entry l r = ok m) :
    m.deleted = true := by
  unfold merge_entry at hMerge
  simp [hDel] at hMerge
  split at hMerge <;> [skip; split at hMerge <;> [skip; split at hMerge]] <;>
    (have hm := rustm_ok_inj hMerge; subst hm; rfl)

theorem merge_entry_tombstone_monotonic_remote
    (l r m : CatalogEntryCore)
    (hDel : r.deleted = true)
    (hMerge : merge_entry l r = ok m) :
    m.deleted = true := by
  unfold merge_entry at hMerge
  by_cases hL : l.deleted = true
  · simp [hL] at hMerge
    split at hMerge <;> [skip; split at hMerge <;> [skip; split at hMerge]] <;>
      (have hm := rustm_ok_inj hMerge; subst hm; rfl)
  · simp [hL, hDel] at hMerge
    split at hMerge <;> [skip; split at hMerge <;> [skip; split at hMerge]] <;>
      (have hm := rustm_ok_inj hMerge; subst hm; rfl)

theorem merge_entry_idempotent_self (a : CatalogEntryCore) :
    merge_entry a a = ok a := by
  unfold merge_entry
  cases a with
  | mk rev del slot =>
    cases del <;> simp

theorem merge_entry_idempotent_absorb
    (a b m : CatalogEntryCore)
    (hMerge : merge_entry a b = ok m) :
    merge_entry m b = ok m := by
  unfold merge_entry at hMerge ⊢
  cases a with
  | mk aRev aDel aSlot =>
    cases b with
    | mk bRev bDel bSlot =>
      cases aDel <;> cases bDel <;> simp at hMerge ⊢ <;>
        (split at hMerge
         · have hm := rustm_ok_inj hMerge; subst hm; simp [*]
         · split at hMerge
           · have hm := rustm_ok_inj hMerge; subst hm; simp [*]
           · split at hMerge
             · have hm := rustm_ok_inj hMerge; subst hm; simp [*]
             · have hm := rustm_ok_inj hMerge; subst hm; simp [*])

end catalog_sync
