export const PAGE_PANE_ID = "page";
export const CHAT_SURFACE_ID = "chat";

export const PANE_SELECTOR = "[data-pane]";
export const PANE_SURFACE_SELECTOR = "[data-pane-surface]";
export const PANE_ENTRY_SELECTOR = "[data-pane-entry]";
export const PANE_STOP_SELECTOR = "[data-pane-stop]";
export const PANE_STOPS_SELECTOR = "[data-pane-stops]";
export const PANE_LEAVING_SELECTOR = "[data-closing], [data-motion='closing'], [inert], [hidden]";

export const ACTIVE_PANE_ATTRIBUTE = "data-pane-active";
export const PANE_CHANGE_ATTRIBUTES = [
  "data-pane",
  "data-pane-view",
  "data-closing",
  "data-motion",
  "data-maximized",
  "inert",
  "hidden",
];

export const paneEntry = { "data-pane-entry": "" } as const;
export const paneStop = { "data-pane-stop": "" } as const;
export const paneStops = { "data-pane-stops": "" } as const;

export function paneAttributes(id: string, view = "") {
  return {
    "data-pane": id,
    "data-pane-view": view,
    "data-focus-halo": "none",
    tabIndex: -1,
  } as const;
}
