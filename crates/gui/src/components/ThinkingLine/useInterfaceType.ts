import { useSyncExternalStore } from "react";

/**
 * A key that changes whenever the interface face or text size may have
 * changed: the typeface pairing (html[data-type]), custom faces and text
 * scale (inline custom properties on html, see hooks/useTheme.ts), and web
 * fonts finishing loading. Text measurements depend on all of them.
 */
export function useInterfaceType(): string {
  return useSyncExternalStore(subscribe, snapshot, () => "");
}

let fontsLoaded = 0;

function snapshot(): string {
  const root = document.documentElement;
  return [
    root.dataset.type ?? "",
    root.style.getPropertyValue("--font-sans"),
    root.style.getPropertyValue("--text-scale"),
    fontsLoaded,
  ].join("|");
}

function subscribe(onChange: () => void): () => void {
  const observer =
    typeof MutationObserver === "undefined"
      ? null
      : new MutationObserver(onChange);
  observer?.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["data-type", "style"],
  });
  const fonts = typeof document.fonts === "undefined" ? null : document.fonts;
  const onFonts = () => {
    fontsLoaded += 1;
    onChange();
  };
  fonts?.addEventListener?.("loadingdone", onFonts);
  return () => {
    observer?.disconnect();
    fonts?.removeEventListener?.("loadingdone", onFonts);
  };
}
