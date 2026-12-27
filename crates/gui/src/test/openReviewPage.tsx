import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { vi } from "vitest";
import { localServerRpcResult } from "../localServerClient";
import { ReviewPage } from "../pages/review/ReviewPage";
import { reviewPath } from "../reviewRoutes";
import type { Daemon } from "./fakeReviews";
import { PaneFrame } from "./PaneFrame";

/** The page of a daemon's review, with `localServerRpcResult` mocked by the test. */
export function openReviewPage(daemon: Daemon, ready: Promise<void> = Promise.resolve()) {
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
      </MemoryRouter>
    </QueryClientProvider>
  );
}
