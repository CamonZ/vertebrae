import type { ReactNode } from "react";
import { Icon } from "../atoms/Icon";

/**
 * Verb glyphs for the GitHub surfaces, in the app's 1.5px line style. A
 * button's left glyph says what it does; the right says where it acts: the
 * GitHub mark when it changes something on GitHub, the outward arrow when it
 * opens GitHub. Local-only actions carry no GitHub mark.
 */
function Glyph({ children }: { children: ReactNode }) {
  return (
    <Icon size="xs" strokeWidth={1.5}>
      {children}
    </Icon>
  );
}

/** Read GitHub again. */
export function RefreshGlyph() {
  return (
    <Glyph>
      <path d="M20 11a8 8 0 1 0-2.3 5.7" />
      <path d="M20 4v7h-7" />
    </Glyph>
  );
}

/** Run a failed job again. */
export function RerunGlyph() {
  return (
    <Glyph>
      <path d="M4 12a8 8 0 1 0 2.3-5.7L4 8.5" />
      <path d="M4 3.5v5h5" />
      <path d="m10.5 9.5 4 2.5-4 2.5Z" />
    </Glyph>
  );
}

/** Stop a running workflow run. */
export function StopGlyph() {
  return (
    <Glyph>
      <circle cx="12" cy="12" r="8.5" />
      <rect x="9" y="9" width="6" height="6" rx="1" />
    </Glyph>
  );
}

/** Dismiss without acting. */
export function CloseGlyph() {
  return (
    <Glyph>
      <path d="m7 7 10 10M17 7 7 17" />
    </Glyph>
  );
}
