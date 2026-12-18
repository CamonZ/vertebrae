/** Fail at the fixture lookup, before an absent value can satisfy a negative assertion. */
export function required<T>(value: T | null | undefined): T {
  if (value == null) throw new Error("Missing test fixture");
  return value;
}
