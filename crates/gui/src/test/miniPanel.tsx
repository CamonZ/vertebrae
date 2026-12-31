import { useState, type ComponentProps } from "react";
import { LocalChatMiniPanel } from "../components/ChatWindow/LocalChatMiniPanel";

type PanelProps = ComponentProps<typeof LocalChatMiniPanel>;
type Controlled = "showCompleted" | "onShowCompletedChange" | "runLocation" | "onRunLocationChange";

/** The sidebar with the manager-owned filters held locally. */
export function StatefulMiniPanel(
  props: Omit<PanelProps, Controlled> &
    Partial<Pick<PanelProps, Controlled>>
) {
  const [showCompleted, setShowCompleted] = useState(false);
  const [runLocation, setRunLocation] = useState<PanelProps["runLocation"]>(null);
  return (
    <LocalChatMiniPanel
      showCompleted={showCompleted}
      onShowCompletedChange={setShowCompleted}
      runLocation={runLocation}
      onRunLocationChange={setRunLocation}
      {...props}
    />
  );
}
