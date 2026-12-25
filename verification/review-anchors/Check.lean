import ReviewAnchors.Verification.ProofObligations
import Lean.Util.CollectAxioms

run_cmd do
  let allowed := #[``propext, ``Classical.choice, ``Quot.sound]
  for theoremName in #[
    ``review_anchors.apply_offset_valid_bounds,
    ``review_anchors.remap_single_hunk_valid_bounds,
    ``review_anchors.remap_single_hunk_after_identity,
    ``review_anchors.apply_offset_monotone,
    ``review_anchors.remap_single_hunk_insertion_inside_outdated,
    ``review_anchors.remap_single_hunk_edit_overlap_outdated
  ] do
    for dependency in ← Lean.collectAxioms theoremName do
      unless allowed.contains dependency do
        throwError "Unexpected axiom in {theoremName}: {dependency}"
