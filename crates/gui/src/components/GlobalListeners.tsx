import { ChatAttentionDrivers } from "./ChatAttentionDrivers";
import { PrSync } from "./PrSync";
import {
  useTaskChangeListener,
  useArtifactChangeListener,
  useDaemonChangeListener,
  useTaskRunChangeListener,
  useWorkflowChangeListener,
  useStepChangeListener,
  useStepExecutionChangeListener,
  useSectionChangeListener,
  useNotificationChangeListener,
  useSessionLogChangeListener,
  useStepTransitionChangeListener,
  useWorkflowTransitionChangeListener,
  usePipelineSummarySync,
} from "../hooks";
import { useReviewChangeListener } from "../hooks/useReviews";
import { useGateChatSync } from "../hooks/useGateChatSync";
import { useAccountReconnect } from "../hooks/useAccountReconnect";
import { useLocalChatEventRouter } from "../hooks/useLocalChatEventRouter";
import { ChatAssociationDrivers } from "./ChatAssociationDrivers";
import { useCatalogProjection } from "../hooks/useCatalogProjection";
import { useRestartForUpdate, useUpdateNotices } from "../hooks/useAppUpdate";
import { useChatWorkspacePersistence } from "../hooks/useChatWorkspacePersistence";

/**
 * Invisible component that activates app-level realtime listeners at the root.
 * Mounting once here guarantees every real-time event reaches the relevant
 * query cache or local store regardless of which page is currently rendered.
 *
 * Individual pages may still call listeners with page-specific callbacks
 * (e.g. onCreated / onDeleted for local derived state), but the base
 * subscription lives here.
 */
export function GlobalListeners() {
  useCatalogProjection();
  useChatWorkspacePersistence();
  useArtifactChangeListener();
  useDaemonChangeListener();
  useTaskChangeListener();
  useTaskRunChangeListener();
  useAccountReconnect();
  useWorkflowChangeListener();
  useStepChangeListener();
  useStepExecutionChangeListener();
  useSectionChangeListener();
  useNotificationChangeListener();
  useSessionLogChangeListener();
  useStepTransitionChangeListener();
  useWorkflowTransitionChangeListener();
  usePipelineSummarySync();
  useLocalChatEventRouter();
  useGateChatSync();
  useReviewChangeListener();
  useUpdateNotices();
  useRestartForUpdate();

  return (
    <>
      <ChatAssociationDrivers />
      <ChatAttentionDrivers />
      <PrSync />
    </>
  );
}
