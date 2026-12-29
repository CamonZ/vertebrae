/** A word of the preview. It keeps its ID while the recognizer revises others. */
export interface Word {
  id: number;
  text: string;
}

/** The most comparisons between two previews. */
const MOST_COMPARED = 250_000;

/** Punctuation and capitals change as a sentence grows. Accents make another word. */
const sound = ({ text }: { text: string }) =>
  text.normalize("NFC").toLowerCase().replace(/[^\p{L}\p{N}]/gu, "") || text;

/** The words of a revised preview. Those said before keep their IDs. */
export function reviseWords(before: readonly Word[], preview: string): Word[] {
  const texts = preview.split(/\s+/).filter(Boolean).map((text) => ({ text }));
  const old = before.map(sound);
  const now = texts.map(sound);
  const kept = new Map<number, number>();

  let first = 0;
  while (first < Math.min(old.length, now.length) && old[first] === now[first]) {
    kept.set(first, first);
    first += 1;
  }
  let [oldEnd, nowEnd] = [old.length, now.length];
  while (oldEnd > first && nowEnd > first && old[oldEnd - 1] === now[nowEnd - 1]) {
    oldEnd -= 1;
    nowEnd -= 1;
    kept.set(nowEnd, oldEnd);
  }
  for (const [at, was] of commonWords(old.slice(first, oldEnd), now.slice(first, nowEnd))) {
    kept.set(first + at, first + was);
  }

  let next = before.reduce((highest, { id }) => Math.max(highest, id), 0);
  return texts.map(({ text }, at) => {
    const was = kept.get(at);
    return { id: (was === undefined ? undefined : before[was]?.id) ?? ++next, text };
  });
}

/** The longest common subsequence, as positions in `now` and `old`. */
function commonWords(old: string[], now: string[]): [number, number][] {
  if (old.length * now.length > MOST_COMPARED) {
    return now.flatMap((word, at): [number, number][] => (old[at] === word ? [[at, at]] : []));
  }
  const width = now.length + 1;
  const lengths = new Uint16Array((old.length + 1) * width);
  const length = (was: number, at: number) => lengths[was * width + at] ?? 0;
  for (let was = old.length - 1; was >= 0; was--) {
    for (let at = now.length - 1; at >= 0; at--) {
      lengths[was * width + at] = old[was] === now[at]
        ? length(was + 1, at + 1) + 1
        : Math.max(length(was + 1, at), length(was, at + 1));
    }
  }
  const pairs: [number, number][] = [];
  let was = 0;
  let at = 0;
  while (was < old.length && at < now.length) {
    if (old[was] === now[at]) pairs.push([at++, was++]);
    else if (length(was + 1, at) >= length(was, at + 1)) was += 1;
    else at += 1;
  }
  return pairs;
}
