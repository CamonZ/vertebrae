// The dictation preview without the rest of the app. `?theme=light` and
// `?accent=jade` set the theme and accent; see the page for the other parameters.
import { createRoot } from "react-dom/client";
import { MemoryRouter } from "react-router-dom";
import { DictationPreviewPage } from "../src/dictation/aurora/preview/DictationPreviewPage";
import { useTheme } from "../src/hooks/useTheme";
import { ACCENTS, usePreferencesStore } from "../src/stores/preferencesStore";
import "../src/index.css";

const params = new URLSearchParams(location.search);
usePreferencesStore.setState({
  theme: params.get("theme") === "light" ? "light" : "dark",
  accent: ACCENTS.find(({ value }) => value === params.get("accent"))?.value ?? "orchid",
});

function Preview() {
  useTheme();
  return <DictationPreviewPage />;
}

createRoot(document.getElementById("root")!).render(
  <MemoryRouter initialEntries={[`/${location.search}`]}><Preview /></MemoryRouter>
);
