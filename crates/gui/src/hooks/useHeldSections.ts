import { useState, type FocusEvent, type PointerEvent } from "react";
import { changedSince, type AttentionSection } from "../utils/taskSummary";

type Sections = readonly AttentionSection[];

export function useHeldSections(current: Sections) {
  const [held, setHeld] = useState<Sections | null>(null);

  const hold = () => {
    setHeld((sections) => sections ?? current);
  };
  const release = () => {
    setHeld(null);
  };

  return {
    sections: held ?? current,
    changes: held ? changedSince(held, current) : 0,
    showChanges: () => {
      setHeld((sections) => sections && current);
    },
    region: {
      onPointerEnter: hold,
      onFocus: hold,
      onPointerLeave: (event: PointerEvent<HTMLElement>) => {
        if (!event.currentTarget.contains(document.activeElement)) release();
      },
      onBlur: (event: FocusEvent<HTMLElement>) => {
        const staysInside = event.currentTarget.contains(event.relatedTarget);
        if (!staysInside && !event.currentTarget.matches(":hover")) release();
      },
    },
  };
}
