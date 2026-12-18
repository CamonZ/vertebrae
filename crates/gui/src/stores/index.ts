// Barrel export for all stores
export { useUIStore } from "./uiStore";
export type { UIStore } from "./uiStore";

export {
  createNotificationInput,
  getUnreadNotificationCount,
  MAX_NOTIFICATIONS,
  useNotificationStore,
} from "./notificationStore";
export type { NotificationStore } from "./notificationStore";

export { sessionLogs } from "../query/sessionLogs";
export type { ExecutionLogBucket, SessionLogBatchEntry } from "../query/sessionLogs";

export { useChatStore } from "./chatStore";
export type { ChatStore, ChatSession, ChatMessage } from "./chatStore";

export { selectProjectScope, resetProjectScopedStores } from "./projectLifecycle";

export {
  GUI_UPDATE_CHANNEL,
  initialGuiUpdateState,
  resetGuiUpdateState,
  useGuiUpdateStore,
} from "./guiUpdateStore";
export type {
  BackendManagement,
  GuiUpdateComponentInfo,
  GuiUpdateComponentKey,
  GuiUpdateComponentStatus,
  GuiUpdateComponents,
  GuiUpdateInfo,
  GuiUpdateState,
  GuiUpdateStatus,
  GuiUpdateVerificationInfo,
  LocalBackendUpdateApplyState,
  LocalBackendUpdateInfo,
  LocalBackendUpdateResult,
  LocalBackendUpdateState,
} from "./guiUpdateStore";
