import { preloadTaskDetailFontAfterStyles } from "./utils/preloadTaskDetailFont";
import { StrictMode, useState, useEffect } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { createRoot, type Root } from "react-dom/client";
import { RouterProvider } from "react-router-dom";
import "./index.css";
import { router } from "./router";
import { SplashScreen, GlobalListeners } from "./components";
import { initializeProjectScope } from "./stores/projectSelection";
import { commands } from "./bindings";
import { useTheme, useInlineCodeStyle } from "./hooks";
import { queryClient } from "./query/queryClient";
import {
  checkGuiUpdateChannels,
  checkLocalBackendUpdate,
  createGuiUpdateScheduler,
  reconcileUpdateAfterRestart,
} from "./update";
import { installActionableReferenceClickRecovery } from "./utils/actionableReferenceClickRecovery";

void preloadTaskDetailFontAfterStyles();

// Dev builds trace focus moves to attribute composer focus losses.
if (import.meta.env.DEV && import.meta.env.MODE !== "test")
  void import("./utils/focusTrace").then(({ installFocusTrace }) =>
    installFocusTrace()
  );

function App() {
  // Appearance (theme, typeface, accent, text size, inline code) applies above
  // the boot splash so the first paint already uses the saved preferences.
  useTheme();
  useInlineCodeStyle();
  const [booting, setBooting] = useState(true);
  const [status, setStatus] = useState("Loading configuration...");
  const [updateScheduler] = useState(() =>
    createGuiUpdateScheduler({
      checkChannels: checkGuiUpdateChannels,
      checkLocalBackend: checkLocalBackendUpdate,
    })
  );

  useEffect(() => installActionableReferenceClickRecovery(), []);

  useEffect(() => {
    updateScheduler.start();
    return () => updateScheduler.stop();
  }, [updateScheduler]);

  useEffect(() => {
    async function bootstrap() {
      let ipcConnected = false;
      let workspaceRestored = false;
      try {
        setStatus("Loading configuration...");
        const projectsResult = await commands.getProjects();
        ipcConnected = projectsResult.status === "ok";
        setStatus("Connecting to backend...");
        const selection = await commands.getCurrentProjectScope();
        if (selection.status === "ok") {
          initializeProjectScope(selection.data);
          workspaceRestored = true;
        }
        setStatus("Ready");
      } catch {
        // Continue to app even if bootstrap checks fail
      }
      void reconcileUpdateAfterRestart({
        workspaceRestored,
        ipcConnected,
      });
      // Brief delay so "Ready" is visible
      await new Promise((r) => setTimeout(r, 300));
      setBooting(false);
    }
    bootstrap();
  }, []);

  if (booting) {
    return (
      <>
        <SplashScreen status={status} />
      </>
    );
  }

  return (
    <>
      <GlobalListeners />
      <RouterProvider router={router} />
    </>
  );
}

// An edit to this module re-runs it under HMR; reuse the mounted root so a
// second root (with its own window listeners, e.g. a second ⌘K handler that
// toggles the palette shut again) is never stacked on the same container.
const root: Root =
  (import.meta.hot?.data.root as Root | undefined) ??
  createRoot(document.getElementById("root")!);
if (import.meta.hot) import.meta.hot.data.root = root;

root.render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      <App />
    </QueryClientProvider>
  </StrictMode>
);
