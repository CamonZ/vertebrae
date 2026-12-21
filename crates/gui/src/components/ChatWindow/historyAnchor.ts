function rows(viewport: HTMLElement) {
  return viewport.querySelectorAll<HTMLElement>("[data-history-key]");
}

export function visibleRow(viewport: HTMLElement) {
  const box = viewport.getBoundingClientRect();

  for (const row of rows(viewport)) {
    const rect = row.getBoundingClientRect();
    if (rect.bottom <= box.top) continue;
    if (rect.top >= box.bottom) break;

    return { key: row.dataset.historyKey, offset: rect.top - box.top };
  }

  return null;
}

export function restoreRow(viewport: HTMLElement, anchor: ReturnType<typeof visibleRow>) {
  if (!anchor) return false;

  for (const row of rows(viewport)) {
    if (row.dataset.historyKey !== anchor.key) continue;

    const top = row.getBoundingClientRect().top - viewport.getBoundingClientRect().top;
    viewport.scrollTop += top - anchor.offset;
    return true;
  }

  return false;
}
