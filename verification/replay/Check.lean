import Replay.Verification.ProofObligations
import Lean.Util.CollectAxioms

run_cmd do
  let allowed := #[``propext, ``Classical.choice, ``Quot.sound]
  for dependency in ← Lean.collectAxioms ``replay.page_partition do
    unless allowed.contains dependency do
      throwError "Unexpected axiom: {dependency}"
