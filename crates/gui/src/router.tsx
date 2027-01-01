import {
  createBrowserRouter,
  Navigate,
  Outlet,
  type RouteObject,
} from "react-router-dom";
import { AppShell } from "./components";
import {
  AttentionPage,
  TasksPage,
  ArtifactsPage,
  SettingsPage,
  DaemonsPage,
  DictationPreviewPage,
  FlowPlayerDevPage,
  NewReviewPage,
  ReviewsPage,
  ThinkingLinesGalleryPage,
  ReviewPage,
  ParakeetPage,
  TaskWorkPage,
} from "./pages";
import { WorkflowAtlas } from "./components/WorkflowAtlas";
import { GuardedRoute, MachineGuard } from "./machineSetup/FirstRun";
import { DEV_FLOWS_PATH, DICTATION_PREVIEW_PATH, THINKING_LINES_GALLERY_PATH } from "./devRoutes";
import { PARAKEET_PATH } from "./parakeetRoute";
import { NEW_REVIEW_PATH, REVIEWS_PATH, reviewPath } from "./reviewRoutes";
import { TASK_WORK_ROUTE } from "./taskWorkRoute";
import { useReturnFromWork } from "./hooks/useReturnFromWork";
import { useRunChatDeepLink } from "./hooks/useRunChatDeepLink";

function RootLayout() {
  // `#task=…&run=…&exec=…` opens a TaskRun in the chat from any page.
  useRunChatDeepLink();
  useReturnFromWork();

  return (
    <AppShell>
      <Outlet />
    </AppShell>
  );
}

export const appRoutes: RouteObject[] = [
  {
    path: "/",
    element: <RootLayout />,
    children: [
      {
        index: true,
        element: <Navigate to="/attention" replace />,
      },
      {
        path: "attention",
        element: (
          <GuardedRoute>
            <AttentionPage />
          </GuardedRoute>
        ),
      },
      {
        path: "design",
        element: (
          <GuardedRoute>
            <WorkflowAtlas />
          </GuardedRoute>
        ),
      },
      {
        path: "tasks",
        element: (
          <GuardedRoute>
            <TasksPage />
          </GuardedRoute>
        ),
      },
      {
        path: "artifacts",
        element: (
          <GuardedRoute>
            <ArtifactsPage />
          </GuardedRoute>
        ),
      },
      ...[
        { path: REVIEWS_PATH, element: <ReviewsPage /> },
        { path: NEW_REVIEW_PATH, element: <NewReviewPage /> },
        { path: reviewPath(":reviewId"), element: <ReviewPage /> },
      ].map(({ path, element }) => ({
        path: path.slice(1),
        element: <GuardedRoute>{element}</GuardedRoute>,
      })),
      {
        path: "settings",
        element: (
          <MachineGuard staysOpen>
            <SettingsPage />
          </MachineGuard>
        ),
      },
      {
        path: PARAKEET_PATH.slice(1),
        element: (
          <MachineGuard>
            <ParakeetPage />
          </MachineGuard>
        ),
      },
      {
        path: "daemons",
        element: (
          <MachineGuard>
            <DaemonsPage />
          </MachineGuard>
        ),
      },
      {
        path: TASK_WORK_ROUTE.slice(1),
        element: (
          <MachineGuard>
            <TaskWorkPage />
          </MachineGuard>
        ),
      },
      // Review gallery and its dictation preview, in every build (sidebar icon
      // behind ⌃⌥⌘⇧G).
      {
        path: THINKING_LINES_GALLERY_PATH.slice(1),
        element: <ThinkingLinesGalleryPage />,
      },
      {
        path: DICTATION_PREVIEW_PATH.slice(1),
        element: <DictationPreviewPage />,
      },
      // Dev-only review page: the flow player.
      ...(import.meta.env.DEV
        ? [{ path: DEV_FLOWS_PATH.slice(1), element: <FlowPlayerDevPage /> }]
        : []),
    ],
  },
];

export const router = createBrowserRouter(appRoutes);
