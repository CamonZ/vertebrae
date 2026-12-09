import { DIFFS_TAG_NAME } from "@pierre/diffs";

function diffShadowRoots(): ShadowRoot[] {
  return Array.from(document.querySelectorAll(DIFFS_TAG_NAME)).flatMap(
    (host) => (host.shadowRoot ? [host.shadowRoot] : [])
  );
}

export function hasTextSelection(): boolean {
  const selection = document.getSelection();
  if (!selection) return false;

  return selection
    .getComposedRanges({ shadowRoots: diffShadowRoots() })
    .some((range) => !range.collapsed);
}
