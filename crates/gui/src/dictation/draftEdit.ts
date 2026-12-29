/** Positions in a draft, in UTF-16 units as a textarea counts them. */
export interface TextRange {
  start: number;
  end: number;
}

/** Text that replaced a range of a draft. */
export interface DraftEdit extends TextRange {
  inserted: string;
}

/** What the textarea knows about an edit the user made. */
export interface EditHint {
  /** The selection the edit was applied to. */
  selection: TextRange;
  /** The caret after the edit. */
  caret: number;
}

const SPLIT_PAIR = /^[\uD800-\uDBFF][\uDC00-\uDFFF]$/;
/** Characters a following word attaches to, as in "(word" or "¿word". */
const OPENS = /[\p{Ps}\p{Pi}¿¡]$/u;
/** Characters that attach to the preceding word, as in "word)" or "word,". */
const CLOSES = /^[\p{Pe}\p{Pf}.,;:!?…]/u;

export const applyEdit = (text: string, { start, end, inserted }: DraftEdit) =>
  text.slice(0, start) + inserted + text.slice(end);

const splitsCharacter = (text: string, at: number) => at > 0 && SPLIT_PAIR.test(text.slice(at - 1, at + 1));

/** The length both texts share at their start, up to a limit, in whole characters. */
function sharedStart(a: string, b: string, limit: number) {
  let length = 0;
  while (length < limit && a[length] === b[length]) length++;
  return splitsCharacter(a, length) || splitsCharacter(b, length) ? length - 1 : length;
}

/** The same for their ends. */
function sharedEnd(a: string, b: string, limit: number) {
  let length = 0;
  while (length < limit && a.at(-1 - length) === b.at(-1 - length)) length++;
  return splitsCharacter(a, a.length - length) || splitsCharacter(b, b.length - length) ? length - 1 : length;
}

/**
 * The edit that turned one draft into the next. In repeated text ("aa" to
 * "aaa") only the hint tells where it happened.
 */
export function editBetween(before: string, after: string, hint?: EditHint): DraftEdit {
  if (hint) {
    const edit = { ...hint.selection, inserted: after.slice(hint.selection.start, hint.caret) };
    if (applyEdit(before, edit) === after) return edit;
  }

  // Everything behind the caret was there before, such as after a deletion.
  const shorter = Math.min(before.length, after.length);
  const tail = sharedEnd(before, after, Math.min(shorter, after.length - (hint?.caret ?? 0)));
  const start = sharedStart(before, after, shorter - tail);
  return { start, end: before.length - tail, inserted: after.slice(start, after.length - tail) };
}

/**
 * Where a range is after an edit. Text typed at a caret stays before it. When
 * an edit reaches into the range, the range closes behind the new text, so
 * nothing the user wrote is ever replaced.
 */
export function followEdit(range: TextRange, edit: DraftEdit): TextRange {
  if (edit.end <= range.start) {
    const moved = edit.inserted.length - (edit.end - edit.start);
    return { start: range.start + moved, end: range.end + moved };
  }
  if (edit.start >= range.end) return range;

  const caret = edit.start + edit.inserted.length;
  return { start: caret, end: caret };
}

/** Puts a transcript in a range, set off from its neighbours by single spaces. */
export function transcriptEdit(draft: string, range: TextRange, transcript: string): DraftEdit | null {
  const words = transcript.trim();
  if (!words) return null;

  const before = draft.slice(0, range.start);
  const after = draft.slice(range.end);
  const spaceBefore = /\S$/.test(before) && !OPENS.test(before) && !CLOSES.test(words);
  const spaceAfter = /^\S/.test(after) && !CLOSES.test(after);

  return { ...range, inserted: (spaceBefore ? " " : "") + words + (spaceAfter ? " " : "") };
}

/**
 * The user's selection after a transcript was inserted: behind the transcript
 * if the caret was there, otherwise on the same text as before.
 */
export function selectionAfterInsert(selection: TextRange, edit: DraftEdit): TextRange {
  const behind = edit.start + edit.inserted.length;
  const moved = edit.inserted.length - (edit.end - edit.start);
  const selected = selection.start < selection.end;
  if (selected && selection.start === edit.start && selection.end === edit.end) return { start: behind, end: behind };

  const follow = (at: number, staysAtEdge: boolean) => {
    if (at < edit.start || (at === edit.start && staysAtEdge)) return at;
    return at >= edit.end ? at + moved : behind;
  };
  return { start: follow(selection.start, false), end: follow(selection.end, selected) };
}
