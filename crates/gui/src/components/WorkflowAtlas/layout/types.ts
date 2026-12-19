import type { SessionDirective } from "../../../bindings";

export type Kind = "llm" | "structured" | "execute" | "route" | "wait" | "human" | "finish" | "stop";
export type Role = "entry" | "process" | "exit";
export type EdgeKind = "forward" | "branch" | "loop" | "cross";

export interface AtlasStep {
  id: string;
  stepId: string;
  workflowId: string;
  name: string;
  stepType: string | null;
  kind: Kind;
  role: Role;
  order: number;
  transitionsTo: string[];
  transitionSessions: Partial<Record<string, SessionDirective>>;
  total: number;
  running: number;
}

export interface AtlasWorkflow {
  id: string;
  name: string;
  description: string | null;
  initialStepId: string | null;
  phase: string;
  factoryName: string | null;
  displayOrder: number;
  isDefault: boolean;
  stepIds: string[];
  total: number;
  running: number;
}

export interface AtlasEdge {
  id: string;
  kind: EdgeKind;
  from: string;
  to: string;
  fromWorkflow: string;
  toWorkflow: string;
  label: string | null;
}

export interface AtlasPhase {
  index: number;
  name: string;
  members: string[];
}

export interface AtlasModel {
  workflows: AtlasWorkflow[];
  steps: AtlasStep[];
  edges: AtlasEdge[];
  phases: AtlasPhase[];
  forwardLabels?: Record<string, string>;
}

export const UNPHASED = "Unphased";
