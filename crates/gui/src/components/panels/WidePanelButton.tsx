import { useContext } from "react";
import {
  PANEL_WIDE_SHORTCUT,
  ariaKeyShortcut,
  shortcutTooltip,
} from "../ChatWindow/chatShortcuts";
import { IconButton } from "./IconButton";
import { WidenIcon } from "./PanelIcons";
import { PanelWidthContext } from "./panelWidthContext";

export function WidePanelButton() {
  const controls = useContext(PanelWidthContext);
  if (!controls) return null;

  const label = controls.wide ? "Restore panel width" : "Widen panel";

  return (
    <IconButton
      onClick={controls.toggleWide}
      ariaLabel={label}
      title={shortcutTooltip(label, PANEL_WIDE_SHORTCUT)}
      pressed={controls.wide}
      keyShortcuts={ariaKeyShortcut(PANEL_WIDE_SHORTCUT)}
      testId="panel-wide-toggle"
    >
      <WidenIcon wide={controls.wide} />
    </IconButton>
  );
}
