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
} from "./pages";
import { WorkflowAtlas } from "./components/WorkflowAtlas";
import { GuardedRoute, MachineGuard } from "./machineSetup/FirstRun";
import { DEV_DICTATION_PATH, DEV_FLOWS_PATH, THINKING_LINES_GALLERY_PATH } from "./devRoutes";
import { PARAKEET_PATH } from "./parakeetRoute";
import { NEW_REVIEW_PATH, REVIEWS_PATH, reviewPath } from "./reviewRoutes";
import { useRunChatDeepLink } from "./hooks/useRunChatDeepLink";

function RootLayout() {
  // `#task=…&run=…&exec=…` opens a TaskRun in the chat from any page.
  useRunChatDeepLink();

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
          <MachineGuard>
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
      // Review gallery, in every build (sidebar icon behind ⌃⌥⌘⇧G).
      {
        path: THINKING_LINES_GALLERY_PATH.slice(1),
        element: <ThinkingLinesGalleryPage />,
      },
      // Dev-only review pages: the flow player and the dictation preview.
      ...(import.meta.env.DEV
        ? [
            { path: DEV_FLOWS_PATH.slice(1), element: <FlowPlayerDevPage /> },
            { path: DEV_DICTATION_PATH.slice(1), element: <DictationPreviewPage /> },
          ]
        : []),
    ],
  },
];

export const router = createBrowserRouter(appRoutes);
