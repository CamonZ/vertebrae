import { useState } from "react";
import { TrashGlyph } from "./SessionDeleteButton";

export function DeleteDiscussionButton({
  label,
  onDelete,
}: {
  label: string;
  onDelete: () => Promise<void>;
}) {
  const [deleting, setDeleting] = useState(false);

  const remove = async () => {
    setDeleting(true);

    try {
      await onDelete();
    } finally {
      setDeleting(false);
    }
  };

  return (
    <button
      type="button"
      className="selection-mini-close"
      aria-label={`Delete discussion on ${label}`}
      aria-busy={deleting || undefined}
      title="Delete discussion"
      disabled={deleting}
      onClick={() => {
        void remove();
      }}
    >
      <TrashGlyph />
    </button>
  );
}
