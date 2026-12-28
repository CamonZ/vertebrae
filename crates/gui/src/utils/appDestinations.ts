import type { NavigateFunction } from "react-router-dom";
import { NEW_REVIEW_PATH, REVIEWS_PATH } from "../reviewRoutes";
import { applyChatIntent } from "./chatVisibility";

export type AppDestinationId = "attention" | "tasks" | "artifacts" | "daemons" | "design" | "chat" | "reviews" | "settings";

interface DestinationBase {
  id: AppDestinationId;
  label: string;
  key: string | null;
}

export type PageDestination = Extract<AppDestination, { kind: "page" }>;

export type AppDestination =
  | (DestinationBase & { kind: "page"; route: string; projectScoped: boolean })
  | (DestinationBase & { kind: "chat" });

export const RAIL_DESTINATIONS: readonly AppDestination[] = [
  { kind: "page", id: "attention", label: "Attention", key: "1", route: "/attention", projectScoped: true },
  { kind: "page", id: "tasks", label: "Tasks", key: "2", route: "/tasks", projectScoped: true },
  { kind: "page", id: "artifacts", label: "Artifacts", key: "3", route: "/artifacts", projectScoped: true },
  { kind: "page", id: "design", label: "Workflows", key: "4", route: "/design", projectScoped: true },
  { kind: "chat", id: "chat", label: "Conversations", key: "5" },
  { kind: "page", id: "reviews", label: "Reviews", key: "6", route: REVIEWS_PATH, projectScoped: true },
  { kind: "page", id: "daemons", label: "Daemons", key: null, route: "/daemons", projectScoped: true },
];

export const SETTINGS_DESTINATION: AppDestination = {
  kind: "page",
  id: "settings",
  label: "Settings",
  key: ",",
  route: "/settings",
  projectScoped: false,
};

const APP_DESTINATIONS = [...RAIL_DESTINATIONS, SETTINGS_DESTINATION];
const KEY_CODES: Record<string, readonly string[]> = { ",": ["Comma"] };

export function pageDestinationAt(pathname: string): PageDestination | undefined {
  return APP_DESTINATIONS.find(
    (destination): destination is PageDestination =>
      destination.kind === "page" &&
      (pathname === destination.route || pathname.startsWith(`${destination.route}/`))
  );
}

export const shortcutLabel = ({ key }: AppDestination) => (key ? `⌘${key}` : undefined);
export const ariaShortcut = ({ key }: AppDestination) => (key ? `Meta+${key}` : undefined);

export function destinationForShortcut(
  event: Pick<KeyboardEvent, "code" | "metaKey" | "ctrlKey" | "altKey" | "shiftKey">
): AppDestination | undefined {
  if (!event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return undefined;
  return APP_DESTINATIONS.find(({ key }) => key && (KEY_CODES[key] ?? [`Digit${key}`, `Numpad${key}`]).includes(event.code));
}

export function openDestination(destination: AppDestination, navigate: NavigateFunction) {
  if (destination.kind === "chat") {
    applyChatIntent("show-chat");
    return;
  }
  if (window.location.pathname === destination.route) {
    applyChatIntent("show-page");
    return;
  }

  void navigate(destination.route, { state: { chatIntent: "show-page" } });
}

/** Navigates even from New review itself, so its search takes focus again. */
export function openNewReview(navigate: NavigateFunction) {
  const isShown = window.location.pathname === NEW_REVIEW_PATH;
  if (isShown) applyChatIntent("show-page");

  void navigate(NEW_REVIEW_PATH, { replace: isShown, state: { chatIntent: "show-page" } });
}
