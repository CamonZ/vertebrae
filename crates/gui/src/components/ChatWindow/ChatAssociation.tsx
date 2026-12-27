import { useRef, useState, type FormEvent } from "react";
import "./chatAssociation.css";

interface ChatAssociationProps {
  linked: boolean;
  diagnostic: string | null;
  onCorrect: (ticketId: string) => Promise<void>;
}

export function ChatAssociation({ linked, diagnostic, onCorrect }: ChatAssociationProps) {
  const details = useRef<HTMLDetailsElement>(null);
  const summary = useRef<HTMLElement>(null);
  const [ticket, setTicket] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const close = () => {
    if (details.current) details.current.open = false;
    summary.current?.focus();
  };

  const correct = async (ticketId: string) => {
    setSaving(true);
    setError(null);

    try {
      await onCorrect(ticketId);
      setTicket("");
      close();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setSaving(false);
    }
  };

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (ticket.trim()) void correct(ticket);
  };

  return (
    <details
      className="chat-association"
      ref={details}
      onKeyDown={(event) => {
        if (event.key === "Escape" && details.current?.open) {
          event.stopPropagation();
          close();
        }
      }}
    >
      <summary
        ref={summary}
        className="ctl ctl-quiet"
        aria-label={linked ? "Change the linked epic, ticket or task" : "Link an epic, ticket or task"}
      >
        {linked ? "Change" : "Link"}
      </summary>

      <div className="association-popover">
        {diagnostic && <p role="status">{diagnostic}</p>}

        <form onSubmit={submit}>
          <label>
            Epic, ticket or task ID
            <input
              className="input"
              value={ticket}
              onChange={(event) => { setTicket(event.target.value); }}
              placeholder="Full ID, short ID, or task key"
            />
          </label>

          {error && <p role="alert" className="association-error">{error}</p>}

          <div className="association-actions">
            <button type="submit" className="btn btn--primary" disabled={saving || !ticket.trim()}>
              {saving ? "Linking…" : "Link"}
            </button>
            {linked && (
              <button
                type="button"
                className="btn btn--ghost"
                disabled={saving}
                onClick={() => void correct("")}
              >
                Unlink
              </button>
            )}
          </div>
        </form>
      </div>
    </details>
  );
}
