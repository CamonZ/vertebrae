import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { expect, vi } from "vitest";
import { localServerRpcResult } from "../localServerClient";
import { ReviewPage } from "../pages/review/ReviewPage";
import { reviewPath } from "../reviewRoutes";
import type { Daemon } from "./fakeReviews";
import { PaneFrame } from "./PaneFrame";

/** The page of a daemon's review, with `localServerRpcResult` mocked by the test; `beside` is what the app shows around it. */
export function openReviewPage(daemon: Daemon, ready: Promise<void> = Promise.resolve(), beside: ReactNode = null) {
  vi.mocked(localServerRpcResult).mockImplementation(async (op, params = {}) => {
    await ready;
    const message = daemon.failing.get(op);
    return message ? { status: "error", error: { message } } : { status: "ok", data: daemon.answer(op, params) as never };
  });
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } })}>
      <MemoryRouter initialEntries={[reviewPath("r1")]}>
        <PaneFrame>
          <Routes>
            <Route path="/reviews" element={<p>All reviews</p>} />
            <Route path={reviewPath(":reviewId")} element={<ReviewPage />} />
          </Routes>
        </PaneFrame>
        {beside}
      </MemoryRouter>
    </QueryClientProvider>
  );
}

/** Goes from the Explainer, which a review opens on, to its code. */
export async function showChanges() {
  fireEvent.click(await screen.findByRole("radio", { name: /^Changes/ }));
  // The diff loads apart from what is around it.
  await waitFor(() => { expect(document.querySelector(".changes-code-view")).not.toBeNull(); });
}
