import TurnDelivery.Verification.ProofObligations
import Lean.Util.CollectAxioms

run_cmd do
  let allowed := #[``propext, ``Classical.choice, ``Quot.sound]
  for theoremName in #[
    ``turn_delivery.dispatched_at_most_once,
    ``turn_delivery.no_silent_drop,
    ``turn_delivery.strict_fifo_queue_order,
    ``turn_delivery.live_owner_prevents_recovery,
    ``turn_delivery.completed_survives_recovery,
    ``turn_delivery.exclusive_owner,
    ``turn_delivery.stale_owner_denied,
    ``turn_delivery.crash_never_auto_retries
  ] do
    for dependency in ← Lean.collectAxioms theoremName do
      unless allowed.contains dependency do
        throwError "Unexpected axiom in {theoremName}: {dependency}"
