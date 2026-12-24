import { useEffect, useRef, useState } from "react";
import type { AssociationWorktree, CheckoutInventory } from "../../bindings";
import { phaseOf } from "../../chat/chatSession";
import { knownWorkingDir } from "../../hooks/localChatLaunch";
import type { ChatSession } from "../../stores/chatStore";
import { readRecord } from "../../utils/chatAssociation/state";
import { available, inventory, selectCheckout, type Props } from "./selectCheckout";

function useChoices(project: string, context: ReturnType<typeof checkoutContext>) {
  const { anchor, execution, recording, failed } = context;
  const [revision, refresh] = useState(0);
  const [choices, setChoices] = useState<CheckoutInventory | null>(null);
  useEffect(() => {
    let active = true;
    void inventory(project, anchor, execution, recording).then((rows) => { if (active) setChoices(rows); });
    return () => { active = false; };
  }, [project, anchor, execution, recording, failed, revision]);
  return { choices, reload: () => { refresh((n) => n + 1); } };
}

function checkoutContext(session: ChatSession) {
  const record = readRecord(session.association);
  const execution = knownWorkingDir(session);
  const recording = record.worktreePath;
  const target = recording ?? execution ?? "";
  const failed = phaseOf(session).kind === "error";
  const resumeFailed = failed && session.providerResumeId && record.selectedWorktree;
  return { execution, recording, target, failed, resumeFailed, anchor: record.repositoryRoot ?? recording };
}

function useCheckout(session: ChatSession) {
  const context = checkoutContext(session);
  const { target, resumeFailed } = context;
  const { choices: result, reload } = useChoices(session.projectPath ?? "", context);
  const missing = result?.missing;
  const choices = result?.choices;
  const warning = missing ? "Checkout unavailable. Choose a worktree" : "";

  const label = missing ? "⚠ Choose worktree" : target.split("/").pop();

  return { warning, label, title: warning || target, name: warning || "Choose worktree: " + target, resumeFailed, target, reload, choices };
}

export function CheckoutPicker(props: Props) {
  const { session } = props;
  const dialog = useRef<HTMLDialogElement>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const disabled = busy || !available(session);
  const { warning, label, title, name, resumeFailed, target, reload, choices } = useCheckout(session);

  async function choose(path: string, fresh = false) {
    setBusy(true);
    try {
      const problem = await selectCheckout(props, path, fresh);
      setError(problem);
      if (problem) reload();
      else dialog.current?.close();
    } finally {
      setBusy(false);
    }
  }

  if (!choices) return null;

  return <>
    <button type="button" className="hc-worktree-slug hc-project-badge-action" data-testid="local-chat-worktree-context"
      aria-haspopup="dialog" title={title} aria-label={name}
      onClick={() => {
        setError("");
        dialog.current?.showModal();
        reload();
      }}>
      {label} ▾
    </button>
    <dialog ref={dialog} className="checkout-picker" aria-label="Choose worktree" onCancel={(event) => { if (busy) event.preventDefault(); }}>
      <h3>Choose worktree</h3>
      {warning && <p role="alert">{warning} for execution and recording.</p>}
      {!available(session) && <p>Wait for the current turn and queue to finish.</p>}
      {choices.length === 0 && <p>No live checkouts found for this repository.</p>}
      <CheckoutRows choices={choices} disabled={disabled} choose={choose} />
      {resumeFailed && <p>The provider may not support resuming in a different directory. Starting fresh keeps local history but loses provider context.
        <button type="button" disabled={disabled} onClick={() => void choose(target, true)}>Use a fresh provider session on next send</button>
      </p>}
      {error && <p role="alert">{error}</p>}
      <button type="button" disabled={busy} onClick={() => { dialog.current?.close(); }}>Cancel</button>
    </dialog>
  </>;
}

function CheckoutRows({ choices, disabled, choose }: {
  choices: AssociationWorktree[]; disabled: boolean; choose: (path: string) => Promise<void>;
}) {
      return choices.map(({ path, branch }, index) => (
        <button type="button" key={path} disabled={disabled} onClick={() => void choose(path)}>
          {index === 0 ? "Main checkout · " : ""}{branch ?? "Detached HEAD"} — {path}
        </button>
      ));
}
