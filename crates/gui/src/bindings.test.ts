import { render, screen } from "@testing-library/react";
import { createElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { commands, events } from "./bindings";
import { unwrapAnchor } from "./components/ChatWindow/reviewAnchors";
import { GithubFailureText } from "./components/ChatWindow/workspace/PrFailure";
import {
  resetLocalServerClientForTests,
  setLocalServerConnectionForTests,
} from "./localServerClient";

describe("bindings desktop-shell and local-server adapters", () => {
  afterEach(() => {
    resetLocalServerClientForTests();
  });

  it("exposes the Proxy-backed Tauri events on the merged events object", () => {
    expect(typeof events.dictationEvent.listen).toBe("function");
    expect(typeof events.localBackendProgressEvent.listen).toBe("function");
    expect(typeof events.vertebraeModelSnapshot.listen).toBe("function");
    expect(typeof events.worktreeChangedEvent.listen).toBe("function");
  });

  it("unwraps createWorkflow response object to its string workflow ID", async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      status: 200,
      json: () => Promise.resolve({
        status: "ok",
        data: {
          kind: "workflow",
          value: { id: "wf-123", name: "Side Panel Created" },
        },
      }),
    });
    setLocalServerConnectionForTests(
      {
        protocolVersion: 1,
        host: "127.0.0.1",
        port: 9999,
        httpUrl: "http://127.0.0.1:9999",
        wsUrl: "ws://127.0.0.1:9999/ws",
        bootEpoch: 1,
        pid: 1,
        bearerToken: "tok",
      },
      fetchMock as unknown as typeof fetch,
    );

    const res = await commands.createWorkflow(
      { project_id: "proj-1", connection_id: "conn-1" },
      {
        name: "Side Panel Created",
        description: null,
        order: 0,
        is_default: false,
        kanban_column: null,
        factory_name: null,
      },
    );

    expect(res).toEqual({ status: "ok", data: "wf-123" });
  });

  it("derives humanInputGateFields matching GateField shape", async () => {
    const fields = await commands.humanInputGateFields({
      type: "object",
      required: ["approved", "reason"],
      properties: {
        approved: { type: "boolean", description: "Should it ship?" },
        reason: { type: "string", description: "Why?" },
        tags: {
          type: "array",
          items: { type: "string", enum: ["risk", "docs"] },
        },
      },
    });

    expect(fields).toEqual([
      {
        name: "approved",
        required: true,
        type: "boolean",
        question: "Should it ship?",
        value_type: "boolean",
        choices: null,
        multiple: false,
        format: null,
      },
      {
        name: "reason",
        required: true,
        type: "string",
        question: "Why?",
        value_type: "string",
        choices: null,
        multiple: false,
        format: null,
      },
      {
        name: "tags",
        required: false,
        type: '("risk" | "docs")[]',
        question: null,
        value_type: "array",
        choices: ["risk", "docs"],
        multiple: true,
        format: null,
      },
    ]);
  });

  it("maps review-anchor RPC error codes to ReviewAnchorError strings for unwrapAnchor", async () => {
    for (const [code, expectedMessage] of [
      ["not_repository", "Selection discussions require a Git repository."],
      ["unborn_head", "Make a first commit to start a selection discussion."],
    ] as const) {
      const fetchMock = vi.fn().mockResolvedValue({
        status: 200,
        json: () =>
          Promise.resolve({
            status: "error",
            error: { code, message: code },
          }),
      });
      setLocalServerConnectionForTests(
        {
          protocolVersion: 1,
          host: "127.0.0.1",
          port: 9999,
          httpUrl: "http://127.0.0.1:9999",
          wsUrl: "ws://127.0.0.1:9999/ws",
          bootEpoch: 1,
          pid: 1,
          bearerToken: "tok",
        },
        fetchMock as unknown as typeof fetch,
      );

      const request = {
        worktree: "/tmp/repo",
        threadId: "thread-1",
        location: {
          path: "src/lib.rs",
          side: "RIGHT" as const,
          source: { kind: "worktree" as const, commit: null },
        },
        range: { startLine: 1, line: 1 },
        subject: { kind: "selection" as const, selectedText: "fn main() {}" },
        parent: null,
      };

      const res = await commands.captureReviewAnchor(request);
      expect(res).toEqual({ status: "error", error: code });
      await expect(
        unwrapAnchor(commands.captureReviewAnchor(request)),
      ).rejects.toThrow(expectedMessage);
    }
  });

  it("preserves camelCase retryAfterSecs on GithubFailure errors and renders wait text", async () => {
    const rateLimitedPayload = JSON.stringify({
      kind: "rate_limited",
      message: "API rate limit exceeded",
      retryAfterSecs: 40,
    });
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce({
        status: 200,
        json: () =>
          Promise.resolve({
            status: "error",
            error: { code: "github_failure", message: rateLimitedPayload },
          }),
      })
      .mockResolvedValueOnce({
        status: 200,
        json: () =>
          Promise.resolve({
            status: "error",
            error: { code: "internal_error", message: "transport failed" },
          }),
      });
    setLocalServerConnectionForTests(
      {
        protocolVersion: 1,
        host: "127.0.0.1",
        port: 9999,
        httpUrl: "http://127.0.0.1:9999",
        wsUrl: "ws://127.0.0.1:9999/ws",
        bootEpoch: 1,
        pid: 1,
        bearerToken: "tok",
      },
      fetchMock as unknown as typeof fetch,
    );

    const parsed = await commands.getGithubPrReviewThreads("/tmp/repo", "main", "o/r", 1, null);
    expect(parsed).toEqual({
      status: "error",
      error: {
        kind: "rate_limited",
        message: "API rate limit exceeded",
        retryAfterSecs: 40,
      },
    });
    if (parsed.status === "error") {
      render(createElement(GithubFailureText, { failure: parsed.error }));
      expect(screen.getByText(/try again in 40s/i)).toBeInTheDocument();
      expect(screen.queryByText(/NaN/)).not.toBeInTheDocument();
    }

    const fallback = await commands.getGithubPrReviewThreads("/tmp/repo", "main", "o/r", 1, null);
    expect(fallback).toEqual({
      status: "error",
      error: {
        kind: "other",
        message: "transport failed",
        retryAfterSecs: null,
      },
    });
  });
});
