import { act, cleanup, render, screen } from "@testing-library/react";
import { StrictMode } from "react";
import { vi } from "vitest";
import { CommentEditor } from "../components/thread/toolChange/CommentEditor";
import { cancelDictation, useDictationStore } from "../dictation/dictation";
import { forgetCommentDrafts, unplacedDraft, useDraftText, type CommentDraft } from "../dictation/drafts";
import { settle } from "./dictationDesk";

/** Comment editors of one chat, any number of them open and mounted as in development, for a dictation service driven by hand. */

const OWNER = { id: "chat", chatId: null };
export const NAMES = ["one", "two", "three"] as const;
export type Name = (typeof NAMES)[number];
export const draftNamed = (name: Name): CommentDraft => unplacedDraft(OWNER, name);

export const acted = { submit: vi.fn(), sendToMain: vi.fn(), edit: vi.fn() };

function Editor({ name, onClose }: { name: Name; onClose: () => void }) {
  const draft = draftNamed(name);
  useDraftText(draft);
  return (
    <section aria-label={name}>
      <CommentEditor
        label={`Comment ${name}`} draft={draft} submitLabel="Add" testIdPrefix={name}
        onSubmit={() => { acted.submit(name, draft.read()); draft.clear(); onClose(); }}
        onSendToMain={acted.sendToMain} onEdit={acted.edit} onCancel={onClose}
      />
    </section>
  );
}

let open: readonly Name[] = [];
let view: ReturnType<typeof render> | null = null;

function Editors() {
  return open.map((name) => <Editor key={name} name={name} onClose={() => { showEditors(open.filter((shown) => shown !== name)); }} />);
}

export const shownEditors = () => open;

export function showEditors(names: readonly Name[]) {
  open = names;
  const editors = <StrictMode><Editors /></StrictMode>;
  act(() => { if (view) view.rerender(editors); else view = render(editors); });
}

export const editor = (name: Name) => screen.getByTestId<HTMLTextAreaElement>(`${name}-input`);

export async function closeEditors() {
  const { session } = useDictationStore.getState();
  if (session) cancelDictation(session.draftId);
  cleanup();
  view = null;
  open = [];
  await settle();
  useDictationStore.setState(useDictationStore.getInitialState(), true);
  forgetCommentDrafts(OWNER.id);
  vi.clearAllMocks();
}
