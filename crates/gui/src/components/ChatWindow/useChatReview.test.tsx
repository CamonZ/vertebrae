import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { beforeEach, expect, it, vi } from "vitest";
import type { commands as bindings, ReviewRecord } from "../../bindings";
import { queryClient } from "../../query";
import { getSelectedProjectScope, initializeProjectScope } from "../../stores/projectSelection";
import { reviewPath } from "../../reviewRoutes";
import { chatSession, seedChats } from "../../test/fakeGithub";
import { testProjectScope } from "../../test/projectScope";
import { TaskActionButton } from "../TaskSummary/TaskActionButton";
import { useChatReview } from "./useChatReview";

const commands = vi.hoisted(() => ({
  listReviews: vi.fn<typeof bindings.listReviews>(), openReview: vi.fn<typeof bindings.openReview>(),
  getProjects: vi.fn<typeof bindings.getProjects>(), setCurrentProject: vi.fn<typeof bindings.setCurrentProject>(),
}));
vi.mock("../../utils/reviewStoryModel", () => ({ reviewStoryModel: () => Promise.reject(new Error("No model")) }));
vi.mock("../../bindings", () => ({ commands }));

const review = (id: string, branch: string, project_id = testProjectScope.project_id) => ({ id, branch, project_id }) as ReviewRecord;
const ok = <T,>(data: T) => ({ status: "ok" as const, data });
const listed = (...reviews: ReviewRecord[]) =>
  commands.listReviews.mockResolvedValue(ok(reviews.map((record) => ({ review: record }))) as Awaited<ReturnType<typeof bindings.listReviews>>);
const opened = (record: ReviewRecord) =>
  commands.openReview.mockResolvedValue(ok({ review: record }) as Awaited<ReturnType<typeof bindings.openReview>>);

function Chat() {
  const link = useChatReview("chat");
  return (
    <>
      <output aria-label="Address">{useLocation().pathname}</output>
      {link ? <button onClick={link.open}>{link.opening ? "Opening" : `Review of ${link.branch}`}</button> : <p>No branch</p>}
      {link?.error && <p role="alert">{link.error}</p>}
    </>
  );
}
const show = (ui = <Chat />) => render(<MemoryRouter initialEntries={["/tasks"]}>{ui}</MemoryRouter>);
const address = () => screen.getByLabelText("Address").textContent;
const follow = () => { fireEvent.click(screen.getByRole("button")); };

beforeEach(() => {
  vi.clearAllMocks();
  queryClient.clear();
  initializeProjectScope(testProjectScope);
  seedChats(chatSession("chat", "/wt/a", "feature/retry"));
  commands.getProjects.mockResolvedValue(ok([
    { slug: "a", project_id: "project-a", path: "/a" }, { slug: "b", project_id: "project-b", path: "/b" },
  ]) as Awaited<ReturnType<typeof bindings.getProjects>>);
});

it("goes to the review its branch has, making none", async () => {
  listed(review("r-other", "feature/other"), review("r-1", "feature/retry"));
  show();
  follow();
  await waitFor(() => { expect(address()).toBe(reviewPath("r-1")); });
  expect(commands.listReviews).toHaveBeenCalledExactlyOnceWith("project-a");
  expect(commands.openReview).not.toHaveBeenCalled();
});

it("makes the review of a branch that has none, once however often it is asked", async () => {
  listed(review("r-other", "feature/other"));
  opened(review("r-new", "feature/retry"));
  show();
  follow();
  follow();
  await waitFor(() => { expect(address()).toBe(reviewPath("r-new")); });
  expect(commands.openReview).toHaveBeenCalledExactlyOnceWith("project-a", { branch: "feature/retry", remote: null, story: null });
});

it("selects the chat's project first when another one is shown", async () => {
  const chat = chatSession("chat", "/wt/b", "feature/retry");
  seedChats({ ...chat, projectPath: "/b" });
  listed(review("r-b", "feature/retry", "project-b"));
  commands.setCurrentProject.mockResolvedValue(ok({ scope: { ...testProjectScope, project_id: "project-b" } }) as Awaited<ReturnType<typeof bindings.setCurrentProject>>);
  show();
  follow();
  await waitFor(() => { expect(address()).toBe(reviewPath("r-b")); });
  expect(commands.listReviews).toHaveBeenCalledExactlyOnceWith("project-b");
  expect(commands.setCurrentProject).toHaveBeenCalledExactlyOnceWith("b");
  expect(getSelectedProjectScope()?.project_id).toBe("project-b");
});

it("says why the review could not be opened, and opens it when asked again", async () => {
  listed();
  commands.openReview.mockResolvedValueOnce({ status: "error", error: { message: "No such branch" } } as Awaited<ReturnType<typeof bindings.openReview>>);
  show();
  follow();
  expect(await screen.findByRole("alert")).toHaveTextContent("The review of feature/retry could not be opened: No such branch");
  expect(address()).toBe("/tasks");

  opened(review("r-new", "feature/retry"));
  follow();
  await waitFor(() => { expect(address()).toBe(reviewPath("r-new")); });
  expect(screen.queryByRole("alert")).toBeNull();
});

it("has no link for a chat without a branch of its own", () => {
  seedChats(chatSession("chat", "/wt/a", "", { ticketId: null }));
  show();
  expect(screen.getByText("No branch")).toBeInTheDocument();
});

it("is where a task's Review changes leads", async () => {
  listed(review("r-1", "feature/retry"));
  show(<><Chat /><TaskActionButton action={{ kind: "review-changes", sessionId: "chat" }} taskTitle="Retry" /></>);
  fireEvent.click(screen.getByTestId("task-summary-action"));
  await waitFor(() => { expect(address()).toBe(reviewPath("r-1")); });
});
