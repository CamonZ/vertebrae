/* ──────────────────────────────────────────────────────────────────
   Workflow Atlas — geometry primitives (pure).

   Ported from the `docs/design/` prototype (wf-elk.js `splitRef`).
   ────────────────────────────────────────────────────────────────── */

/**
 * Split a step ref (`"<workflowId>.<stepId>"`) at the first dot.
 * Workflow ids may themselves contain dots is not expected, but stepIds can —
 * splitting on the *first* dot matches the prototype's `splitRef`.
 */
export function splitRef(ref: string): [workflowId: string, stepId: string] {
  const i = ref.indexOf(".");
  return [ref.slice(0, i), ref.slice(i + 1)];
}
