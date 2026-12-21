export const replaceAt = <T,>(items: readonly T[], index: number, item: T): T[] =>
  items.map((other, at) => (at === index ? item : other));

export const removeAt = <T,>(items: readonly T[], index: number): T[] => items.filter((_, at) => at !== index);

export function nextName(prefix: string, taken: readonly string[]): string {
  const names = new Set(taken);
  let index = taken.length + 1;
  while (names.has(`${prefix}${String(index)}`)) index += 1;

  return `${prefix}${String(index)}`;
}
