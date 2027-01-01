import {
  useEffect,
  useRef,
  useState,
  type ReactElement,
  type ReactNode,
} from "react";
import { NavLink, useLocation, useNavigate } from "react-router-dom";
import { Tooltip } from "./atoms/Tooltip";
import { Icon } from "./atoms/Icon";
import { updateRequest } from "../appUpdate";
import { useUpdateStatus } from "../hooks/useAppUpdate";
import { useLocalBackendUpdateStore } from "../stores/localBackendUpdateStore";
import { THINKING_LINES_GALLERY_PATH } from "../devRoutes";
import {
  ariaShortcut,
  destinationForShortcut,
  openDestination,
  RAIL_DESTINATIONS,
  SETTINGS_DESTINATION,
  shortcutLabel,
  type AppDestination,
  type AppDestinationId,
} from "../utils/appDestinations";
import { applyChatIntent, routeChatIntent, useChatPageShown } from "../utils/chatVisibility";

const RAIL_ITEM_CLASS = [
  "group relative flex h-7 w-7 items-center justify-center rounded-[var(--radius-md)]",
  "transition-[background-color,color] duration-[var(--t-fast)] ease-[var(--ease-default)]",
].join(" ");

function railItemClass(active: boolean) {
  return [
    RAIL_ITEM_CLASS,
    active
      ? "bg-[var(--color-accent-wash)] text-[var(--color-accent)]"
      : "text-[var(--color-fg-mute)] hover:bg-[var(--color-bg-1)] hover:text-[var(--color-fg)]",
  ].join(" ");
}

function RailItemContent({
  id,
  icon,
  active,
  withDot,
}: {
  id: string;
  icon: ReactNode;
  active: boolean;
  withDot?: boolean | undefined;
}) {
  return (
    <>
      {active && (
        <span
          aria-hidden
          className="absolute left-[-8px] top-1/2 h-5 w-0.5 -translate-y-1/2 rounded-r bg-[var(--color-accent)] shadow-[0_0_6px_var(--color-accent-glow)]"
        />
      )}
      <span className="relative shrink-0">
        {icon}
        {withDot && (
          <span
            aria-hidden
            data-testid={`sidebar-nav-${id}-badge`}
            className="absolute -right-1 -top-1 h-1.5 w-1.5 rounded-full bg-[var(--color-accent)] shadow-[0_0_4px_var(--color-accent-glow)]"
          />
        )}
      </span>
    </>
  );
}

function RailTooltip({
  label,
  shortcut,
  children,
}: {
  label: string;
  shortcut?: string | undefined;
  children: ReactElement;
}) {
  return (
    <Tooltip
      portal
      placement="right"
      label={
        <span className="flex items-center gap-2">
          {label}
          {shortcut && (
            <kbd className="font-mono text-[var(--color-fg-mute)]">
              {shortcut}
            </kbd>
          )}
        </span>
      }
    >
      {children}
    </Tooltip>
  );
}

interface RailLinkProps {
  id: string;
  label: string;
  to: string;
  icon: ReactNode;
  destination?: AppDestination;
  covered?: boolean;
  withDot?: boolean | undefined;
}

function RailLink({
  id,
  label,
  to,
  icon,
  destination,
  covered = false,
  withDot,
}: RailLinkProps) {
  return (
    <li>
      <RailTooltip
        label={label}
        shortcut={destination && shortcutLabel(destination)}
      >
        <NavLink
          to={to}
          data-testid={`sidebar-nav-${id}`}
          aria-label={label}
          aria-keyshortcuts={destination && ariaShortcut(destination)}
          aria-current={covered ? "false" : "page"}
          onClick={() => {
            applyChatIntent("show-page");
          }}
          className={({ isActive }) => railItemClass(isActive && !covered)}
        >
          {({ isActive }) => (
            <RailItemContent
              id={id}
              icon={icon}
              active={isActive && !covered}
              withDot={withDot}
            />
          )}
        </NavLink>
      </RailTooltip>
    </li>
  );
}

function RailChatButton({
  destination,
  active,
}: {
  destination: AppDestination;
  active: boolean;
}) {
  return (
    <li>
      <RailTooltip
        label={destination.label}
        shortcut={shortcutLabel(destination)}
      >
        <button
          type="button"
          data-testid={`sidebar-nav-${destination.id}`}
          aria-label={destination.label}
          aria-keyshortcuts={ariaShortcut(destination)}
          aria-current={active ? "page" : undefined}
          onClick={() => {
            applyChatIntent("show-chat");
          }}
          className={railItemClass(active)}
        >
          <RailItemContent
            id={destination.id}
            icon={RAIL_ICONS[destination.id]}
            active={active}
          />
        </button>
      </RailTooltip>
    </li>
  );
}

function RailDestination({
  destination,
  chatExpanded,
  withDot,
}: {
  destination: AppDestination;
  chatExpanded: boolean;
  withDot?: boolean | undefined;
}) {
  if (destination.kind === "chat") {
    return <RailChatButton destination={destination} active={chatExpanded} />;
  }

  return (
    <RailLink
      id={destination.id}
      label={destination.label}
      to={destination.route}
      icon={RAIL_ICONS[destination.id]}
      destination={destination}
      covered={chatExpanded}
      withDot={withDot}
    />
  );
}

const RAIL_ICONS: Record<AppDestinationId, ReactNode> = {
  attention: (
    <Icon size="sm" strokeWidth={2}>
      <path d="M22 12h-6l-2 3h-4l-2-3H2" />
      <path d="M5.5 5.1 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.5-6.9A2 2 0 0 0 16.8 4H7.2a2 2 0 0 0-1.7 1.1Z" />
    </Icon>
  ),
  tasks: (
    <Icon size="sm" strokeWidth={2}>
      <line x1="8" y1="6" x2="21" y2="6" />
      <line x1="8" y1="12" x2="21" y2="12" />
      <line x1="8" y1="18" x2="21" y2="18" />
      {/* Round caps are required for zero-length dot lines to render. */}
      <line x1="3" y1="6" x2="3.01" y2="6" />
      <line x1="3" y1="12" x2="3.01" y2="12" />
      <line x1="3" y1="18" x2="3.01" y2="18" />
    </Icon>
  ),
  artifacts: (
    <Icon size="sm" strokeWidth={2}>
      <path d="M4 4h10l6 6v10H4z" />
      <path d="M14 4v6h6" />
    </Icon>
  ),
  daemons: (
    <Icon size="sm" strokeWidth={2}>
      <rect x="4" y="4" width="16" height="16" rx="2" />
      <path d="M8 9h8M8 13h8M8 17h4" />
      <path d="M12 1v3M12 20v3M1 12h3M20 12h3" />
    </Icon>
  ),
  design: (
    <Icon size="sm" strokeWidth={2}>
      <circle cx="5" cy="6" r="3" />
      <circle cx="19" cy="6" r="3" />
      <circle cx="12" cy="18" r="3" />
      <path d="m7 8 4 8M17 8l-4 8" />
    </Icon>
  ),
  chat: (
    <Icon size="sm" strokeWidth={2}>
      <path d="M20 11.5a7.5 7.5 0 0 1-7.5 7.5H5l1.7-3.4A7.5 7.5 0 1 1 20 11.5Z" />
    </Icon>
  ),
  reviews: (
    <Icon size="sm" strokeWidth={2}>
      <circle cx="6" cy="6" r="3" />
      <circle cx="6" cy="18" r="3" />
      <circle cx="18" cy="18" r="3" />
      <path d="M6 9v6M18 15V9a3 3 0 0 0-3-3h-3" />
    </Icon>
  ),
  settings: (
    <Icon size="sm" strokeWidth={2}>
      <path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0L6.2 6.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.09a2 2 0 0 1 1 1.74v.5a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.38a2 2 0 0 0-.73-2.73l-.15-.09a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z" />
      <circle cx="12" cy="12" r="3" />
    </Icon>
  ),
};

/** Review gallery of the thinking-line shaders (shown with ⌃⌥⌘⇧G). */
const THINKING_LINES_GALLERY_NAV_ITEM = {
  id: "gallery-thinking-lines",
  to: THINKING_LINES_GALLERY_PATH,
  label: "Thinking lines gallery",
  icon: (
    <Icon size="sm" strokeWidth={2}>
      <path d="M2 12h3l2-6 4 12 3-9 2 3h6" />
    </Icon>
  ),
} as const;

/**
 * Application sidebar. 48px fixed width, icon-only nav, with Settings pinned
 * to the bottom.
 */
export function Sidebar() {
  const location = useLocation();
  const navigate = useNavigate();
  const { data: updateStatus } = useUpdateStatus();
  const hasBackendUpdate = useLocalBackendUpdateStore(
    (state) => state.update !== null
  );
  const hasUpdate =
    hasBackendUpdate ||
    (updateStatus !== undefined && updateRequest(updateStatus) !== null);
  const chatExpanded = useChatPageShown();
  const previousPathname = useRef(location.pathname);
  const [galleriesVisible, setGalleriesVisible] = useState(false);

  useEffect(() => {
    if (previousPathname.current === location.pathname) return;
    previousPathname.current = location.pathname;
    applyChatIntent(routeChatIntent(location.state));
  }, [location.pathname, location.state]);

  // ⌃⌥⌘⇧G toggles the review-gallery icons. Matched on `code`: Option
  // rewrites `key` on macOS.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        event.code !== "KeyG" ||
        !(event.ctrlKey && event.altKey && event.metaKey && event.shiftKey) ||
        event.defaultPrevented ||
        event.isComposing ||
        event.repeat
      ) {
        return;
      }
      event.preventDefault();
      setGalleriesVisible((visible) => !visible);
    };

    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const destination = destinationForShortcut(event);
      if (
        !destination ||
        event.defaultPrevented ||
        event.isComposing ||
        event.repeat ||
        document.querySelector('[role="dialog"], [aria-modal="true"]')
      ) {
        return;
      }

      event.preventDefault();
      openDestination(destination, navigate);
    };

    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [navigate]);

  return (
    <aside
      aria-label="Sidebar navigation"
      className={[
        // Uniform 4px gap (`gap-1`) mirrors the design rail's `.app-rail { gap: 4px }`.
        "relative flex w-12 shrink-0 flex-col items-center gap-1 py-1.5",
        "bg-[var(--surface-chrome)]",
      ].join(" ")}
    >
      <nav aria-label="Main navigation" className="flex-1">
        <ul role="list" className="flex flex-col items-center gap-1">
          {RAIL_DESTINATIONS.map((destination) => (
            <RailDestination
              key={destination.id}
              destination={destination}
              chatExpanded={chatExpanded}
            />
          ))}
        </ul>
      </nav>
      <ul
        role="list"
        className="flex flex-col items-center gap-1 pb-1"
        data-testid="sidebar-settings-utility"
      >
        {galleriesVisible && (
          <RailLink
            {...THINKING_LINES_GALLERY_NAV_ITEM}
            covered={chatExpanded}
          />
        )}
        <RailDestination
          destination={SETTINGS_DESTINATION}
          chatExpanded={chatExpanded}
          withDot={hasUpdate}
        />
      </ul>
    </aside>
  );
}
