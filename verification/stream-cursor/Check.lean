import StreamCursor.Verification.ProofObligations
import Lean.Util.CollectAxioms

run_cmd do
  let allowed := #[``propext, ``Classical.choice, ``Quot.sound]
  for theoremName in #[
    ``stream_cursor.reconcile_overflow_always_resnapshots,
    ``stream_cursor.reconcile_epoch_mismatch_always_resnapshots,
    ``stream_cursor.reconcile_duplicate_never_applies,
    ``stream_cursor.reconcile_delta_applied_zero_gaps
  ] do
    for dependency in ← Lean.collectAxioms theoremName do
      unless allowed.contains dependency do
        throwError "Unexpected axiom in {theoremName}: {dependency}"
