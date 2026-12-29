// The dictation preview without the rest of the app. `?theme=light` sets the
// theme; see the page for the other parameters.
import { createRoot } from "react-dom/client";
import { MemoryRouter } from "react-router-dom";
import { DictationPreviewPage } from "../src/dictation/aurora/preview/DictationPreviewPage";
import { useTheme } from "../src/hooks/useTheme";
import { usePreferencesStore } from "../src/stores/preferencesStore";
import "../src/index.css";

const theme = new URLSearchParams(location.search).get("theme");
usePreferencesStore.setState({ theme: theme === "light" ? "light" : "dark" });

function Preview() {
  useTheme();
  return <DictationPreviewPage />;
}

createRoot(document.getElementById("root")!).render(
  <MemoryRouter initialEntries={[`/${location.search}`]}><Preview /></MemoryRouter>
);
