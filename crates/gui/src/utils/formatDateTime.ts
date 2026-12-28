/** A date and time in the reader's own form: "Dec 28, 2026, 2:03 PM". */
export const formatDateTime = (iso: string) =>
  new Date(iso).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
