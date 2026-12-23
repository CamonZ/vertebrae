import CatalogSync.Verification.ProofObligations
import Lean.Util.CollectAxioms

run_cmd do
  let allowed := #[``propext, ``Classical.choice, ``Quot.sound]
  for theoremName in #[
    ``catalog_sync.merge_entry_tombstone_monotonic_local,
    ``catalog_sync.merge_entry_tombstone_monotonic_remote,
    ``catalog_sync.merge_entry_idempotent_self,
    ``catalog_sync.merge_entry_idempotent_absorb
  ] do
    for dependency in ← Lean.collectAxioms theoremName do
      unless allowed.contains dependency do
        throwError "Unexpected axiom in {theoremName}: {dependency}"
