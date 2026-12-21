import type { ReactNode } from "react";
import type { AssistantMessageLifecycle } from "../../types/conversation";

export type ThreadMode = "timed" | "bare";
export type ThreadReveal = "deep" | "shallow";

export interface ThreadCapabilities {
  mode: ThreadMode;
  reveal: ThreadReveal;
  interactive?: boolean;
  readOnly?: boolean;
}

export type StepKind =
  | "llm"
  | "structured"
  | "execute"
  | "route"
  | "human"
  | "wait"
  | "stop"
  | "finish";

export type ThreadStatus = "ok" | "err" | "waiting" | "running";

export interface ThreadStep {
  to: string;
  kind: StepKind;
  at?: string;
  rel?: string;
  runtime?: string;
}

export interface ThreadSummary {
  turns?: number;
  tools?: number;
  status?: ThreadStatus;
  dur?: string;
}

export interface BaseMessage {
  evt: string;
  at?: string;
  rel?: string;
  id?: string;
}

export type UserRole = "human" | "prompt";

export interface UserMessage extends BaseMessage {
  historyKey?: string;
  type: "user";
  role?: UserRole;
  label?: string;
  text?: string;
  textFormat?: "plain" | "markdown" | "comments";
  body?: ReactNode;
}

export interface SystemMessage extends BaseMessage {
  type: "system";
  label?: string;
  text?: string;
  body?: ReactNode;
}

export interface ToolMessage extends BaseMessage {
  reportedSummary?: string;
  type: "tool";
  activityInput?: { name: string; input: Record<string, unknown> };
  recordedResult?: string;
  rawInput?: string;
  toolId?: string;
  payloadDiffs?: { path: string; diff: string }[];
  name?: string;
  cmd?: string;
  kind?: "shell" | "fn";
  args?: ReactNode;
  flag?: string;
  em?: string;
  summary?: string;
  body?: ReactNode;
  dur?: string;
  status?: "pending" | "ok" | "err" | "done";
  error?: boolean;
  collapsed?: boolean;
  onToggle?: () => void;
}

export interface AgentMessage extends BaseMessage {
  referenceReplyId?: string;
  type: "agent";
  speaker?: string;
  model?: string;
  prose?: ReactNode;
  proseFormat?: "markdown" | "plain";
  reasoning?: boolean;
  tools?: ToolMessage[];
  streaming?: boolean;
  itemId?: string;
  lifecycle?: AssistantMessageLifecycle;
}

export interface WaitMessage extends BaseMessage {
  type: "wait";
  text?: string;
  wid?: string;
  childRunIds?: string[];
}

export interface ErrorMessage extends BaseMessage {
  type: "error";
  title?: string;
  sub?: string;
  severity?: "warning";
}

export interface GateEvaluationMessage extends BaseMessage {
  type: "gate_evaluation";
  attempt: number;
  verdict: unknown;
}

export interface ResolutionSubmissionMessage extends BaseMessage {
  type: "resolution_submission";
  artifact: string;
  executionId: string;
  values: unknown;
}

export interface ResultMessage extends BaseMessage {
  type: "result";
  label?: string;
  body: string;
}

export interface ActivityMessage extends BaseMessage {
  type: "activity";
  variant: "heartbeat" | "progress" | "banner" | "notification";
  label: string;
  text: string;
  tone?: "info" | "warn";
}

export interface SpawnMessage {
  type: "spawn";
  thread: Thread;
  evt?: string;
}

export type Message =
  | UserMessage
  | SystemMessage
  | AgentMessage
  | ToolMessage
  | WaitMessage
  | ErrorMessage
  | GateEvaluationMessage
  | ResolutionSubmissionMessage
  | ResultMessage
  | ActivityMessage
  | SpawnMessage;

export interface Turn {
  id: string;
  messages: Message[];
}

export interface Thread {
  id: string;
  label?: string;
  step?: ThreadStep;
  kind?: StepKind;
  spawnLabel?: string;
  summary?: ThreadSummary;
  turns: Turn[];
}

export interface Run {
  id: string;
  threads: Thread[];
}

export interface ThreadNavNode {
  id: string;
  label: string;
  kind: StepKind;
  depth: number;
  summary: ThreadSummary;
}
