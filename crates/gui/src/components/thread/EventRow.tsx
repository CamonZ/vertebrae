import { useId, useState, type ReactNode } from "react";
import { ClipboardIconButton } from "../shared/ClipboardIconButton";
import { KIND_LABELS } from "../WorkflowAtlas/stepKinds";
import { IdChip, RunChip } from "../shared/HearthPrimitives";
import { Card } from "../molecules/Card";
import { MarkdownContent, PlainTextContent } from "../shared/MarkdownContent";
import { SentComments } from "../ChatWindow/SentComments";
import { ToolActivityGroup } from "./toolActivity/ToolActivityGroup";
import { ChangeUnavailable, PayloadDiffs, ToolChangeBlock } from "./toolChange/ToolChangeBlock";
import { useWorktreeDelta } from "./toolChange/useWorktreeDelta";
import { messageMatches, useThreadFindQuery } from "./find";
import type {
  ActivityMessage,
  AgentMessage,
  ErrorMessage,
  GateEvaluationMessage,
  Message,
  ResolutionSubmissionMessage,
  ResultMessage,
  StepKind,
  ToolMessage,
  UserMessage,
  UserRole,
  WaitMessage,
} from "./types";

function LogProse({
  prose, proseFormat = "markdown", lifecycle, streaming, responseId, itemId,
}: {
  prose?: ReactNode;
  proseFormat?: AgentMessage["proseFormat"] | undefined;
  lifecycle?: AgentMessage["lifecycle"] | undefined;
  streaming?: boolean | undefined;
  responseId?: string | undefined;
  itemId?: string | undefined;
}): ReactNode {
  const isStreaming = lifecycle ? lifecycle === "streaming" : Boolean(streaming);
  const isCompleted = (lifecycle ?? (streaming ? "streaming" : "completed")) === "completed";
  if (prose == null && !isStreaming) return null;
  const plain = proseFormat === "plain" || (lifecycle ? lifecycle !== "completed" : Boolean(streaming));
  const inner = typeof prose === "string" && !plain
    ? <MarkdownContent text={prose} {...(responseId ? { referenceReplyId: responseId } : {})} />
    : prose;
  return (
    <div
      className={`evprose${plain ? " evprose--plain" : ""}`}
      {...(isCompleted && responseId
        ? {
            "data-local-chat-assistant-response-id": responseId,
            ...(itemId ? { "data-local-chat-assistant-item-id": itemId } : {}),
          }
        : {})}
    >
      {inner}
      {isStreaming ? <span className="ev-cursor" /> : null}
    </div>
  );
}

function prettyJson(value: unknown): string {
  try {
    return JSON.stringify(value, null, 2) ?? "null";
  } catch {
    return typeof value === "string" ? value : "[unserializable]";
  }
}

function EventWhen({ at, rel, id }: { at?: string | undefined; rel?: string | undefined; id?: string | undefined }): ReactNode {
  if (at === undefined && rel === undefined && id === undefined) return <div className="evwhen" />;
  return (
    <div className="evwhen">
      {at}
      {rel ? <span className="rel">{rel}</span> : null}
      {id ? <IdChip id={id} /> : null}
    </div>
  );
}

function RowFrame({
  className, at, rel, id, onClick, children, historyKey,
}: {
  className: string;
  historyKey?: string | undefined;
  at?: string | undefined;
  rel?: string | undefined;
  id?: string | undefined;
  onClick?: (() => void) | undefined;
  children: ReactNode;
}): ReactNode {
  return (
    <div className={className} data-history-key={historyKey} onClick={onClick} {...(onClick ? { "data-clickable": "" } : {})}>
      <EventWhen at={at} rel={rel} id={id} />
      {children}
    </div>
  );
}

function EventCardRow({
  evt, selected, onClick, children,
}: {
  evt?: string;
  selected?: boolean | undefined;
  onClick?: (() => void) | undefined;
  children: ReactNode;
}): ReactNode {
  return (
    <div className={`evrow evrow--system${selected ? " sel" : ""}`} data-evt={evt} onClick={onClick} {...(onClick ? { "data-clickable": "" } : {})}>
      <div className="evbody">{children}</div>
    </div>
  );
}

function GateEvaluationRow(props: GateEvaluationMessage & { selected?: boolean | undefined; onClick?: (() => void) | undefined }): ReactNode {
  return (
    <EventCardRow evt={props.evt} selected={props.selected} onClick={props.onClick}>
      <Card header="Resolution rejected" headerAction={<RunChip small force state="failed" label={`Attempt ${String(props.attempt)}`} />} className="w-full">
        <pre className="max-h-64 overflow-auto font-mono text-secondary whitespace-pre-wrap text-[var(--color-fg-soft)]">{prettyJson(props.verdict)}</pre>
      </Card>
    </EventCardRow>
  );
}

function ResolutionSubmissionRow(props: ResolutionSubmissionMessage & { selected?: boolean | undefined; onClick?: (() => void) | undefined }): ReactNode {
  return (
    <EventCardRow evt={props.evt} selected={props.selected} onClick={props.onClick}>
      <Card header="Resolution submitted" headerAction={<RunChip small force state="running" label="Under review" />} footer={<IdChip id={props.executionId} kind="step execution" />} className="w-full">
        <pre className="max-h-64 overflow-auto font-mono text-secondary whitespace-pre-wrap text-[var(--color-fg-soft)]">{prettyJson(props.values)}</pre>
      </Card>
    </EventCardRow>
  );
}

type ToolRowProps = Omit<ToolMessage, "type" | "evt" | "at" | "rel" | "id">;

export function ToolChanges(props: ToolRowProps): ReactNode {
  const change = useWorktreeDelta(props.toolId);
  const settled = props.status !== "pending" || Boolean(props.error);
  if (settled && !props.payloadDiffs && change.status === "ready") {
    return <ToolChangeBlock delta={change.delta} toolName={props.name ?? props.cmd} {...(props.toolId ? { toolId: props.toolId } : {})} />;
  }
  if (props.payloadDiffs) return <PayloadDiffs diffs={props.payloadDiffs} />;
  return settled && change.status === "invalid" ? <ChangeUnavailable /> : null;
}

export function ToolRow(props: ToolRowProps): ReactNode {
  const change = useWorktreeDelta(props.toolId);
  const settled = props.status !== "pending" || Boolean(props.error);
  if (settled && !props.payloadDiffs && change.status === "ready") {
    return <ToolChangeBlock delta={change.delta} toolName={props.name ?? props.cmd} {...(props.toolId ? { toolId: props.toolId } : {})} />;
  }
  return <ToolCallRow {...props} changeUnavailable={settled && change.status === "invalid"} />;
}

function toolArgs(props: ToolRowProps): ReactNode {
  if (props.args != null) return props.args;
  if (props.flag == null && props.em == null) return null;
  return (
    <>
      {props.flag ? <span className="flag">{props.flag} </span> : null}
      {props.em ? <em>{props.em}</em> : null}
    </>
  );
}

function ToolCallRow({ changeUnavailable, ...props }: ToolRowProps & { changeUnavailable: boolean }): ReactNode {
  const controlled = props.onToggle !== undefined;
  const [localCollapsed, setLocalCollapsed] = useState(Boolean(props.collapsed));
  const bodyId = useId();
  const status = props.error || props.status === "err" ? "err" : props.status === "pending" ? "pending" : "ok";
  const pending = status === "pending";
  const isShell = props.kind === "shell" || (props.cmd !== undefined && props.name === undefined);
  const hasBody = !pending && ((props.body != null && props.body !== "") || Boolean(props.payloadDiffs));
  const findMatch = messageMatches({ ...props, type: "tool", evt: "" }, useThreadFindQuery());
  const collapsed = (controlled ? Boolean(props.collapsed) : localCollapsed) && !findMatch;
  const toggle = controlled ? props.onToggle : () => { setLocalCollapsed((c) => !c); };
  const args = toolArgs(props);
  const cls = `evtool${isShell ? " shell" : ""}${status === "err" ? " err" : pending ? " pending" : ""}${hasBody ? " has-body" : ""}${hasBody && collapsed ? " collapsed" : ""}`;
  const header = (
    <>
      <span className={pending ? "evtool-spin" : "evtool-dot"} />
      {isShell ? <span className="evtool-prompt">$</span> : null}
      <span className="evtool-name">{props.name ?? props.cmd}</span>
      {args ? <span className="evtool-args">{args}</span> : null}
      {props.summary ? <span className="evtool-sum">{pending ? "running…" : props.summary}</span> : null}
      {props.dur ? <span className="evtool-dur">{props.dur}</span> : null}
      {hasBody ? <span className="evtool-chev">▾</span> : null}
    </>
  );
  return (
    <div className={cls}>
      {hasBody ? (
        <button type="button" className="evtool-hd" onClick={toggle} aria-controls={collapsed ? undefined : bodyId} aria-expanded={!collapsed}>
          {header}
        </button>
      ) : (
        <div className="evtool-hd">{header}</div>
      )}
      {changeUnavailable && !props.payloadDiffs ? <ChangeUnavailable /> : null}
      {hasBody && !collapsed ? (
        <div className={`evtool-bd${props.payloadDiffs ? " is-diff" : ""}`} id={bodyId}>
          {props.payloadDiffs ? <PayloadDiffs diffs={props.payloadDiffs} /> : typeof props.body === "string" ? <PlainTextContent text={props.body} /> : props.body}
        </div>
      ) : null}
    </div>
  );
}

export interface StepDividerProps {
  at?: string;
  rel?: string;
  to?: string;
  kind?: StepKind;
  runtime?: string;
  selected?: boolean;
  onClick?: () => void;
}

export function StepDivider({ at, rel, to, kind = "llm", runtime, selected, onClick }: StepDividerProps): ReactNode {
  return (
    <div className={`evstep kind-${kind}${selected ? " sel" : ""}`}>
      <EventWhen at={at} rel={rel} />
      <div className="evstep-head" onClick={onClick}>
        <span className="evstep-tick" />
        <span className="evstep-arrow">→</span>
        <span className="evstep-name">{to}</span>
        <span className="evstep-kind">{KIND_LABELS[kind]}</span>
        {runtime ? <span className="evstep-rt">{runtime}</span> : null}
      </div>
    </div>
  );
}

function MessageCopyButton({ text }: { text: string }): ReactNode {
  return <ClipboardIconButton text={text} label="Copy raw Markdown" className="ev-reply-copy" wrapperClassName="ms-auto" />;
}

function UserBody({
  role = "human", label, text, textFormat = "plain", body,
}: {
  role?: UserRole | undefined;
  label?: string | undefined;
  text?: string | undefined;
  textFormat?: UserMessage["textFormat"] | undefined;
  body?: ReactNode;
}): ReactNode {
  const [open, setOpen] = useState(false);
  const isPrompt = role === "prompt";
  return (
    <div className="evbody">
      <div className="ev-promptline">
        <span className="ev-you">{label || (isPrompt ? "Prompt" : "You")}</span>
        {!isPrompt && text ? <MessageCopyButton text={text} /> : null}
        {body ? (
          <button className={`ev-expand${open ? " open" : ""}`} onClick={() => { setOpen(!open); }}>
            <span className="chev">▸</span>
            {open ? "hide input" : "show input"}
          </button>
        ) : null}
      </div>
      {text ? (
        <div className="ev-text">
          {textFormat === "comments" ? <SentComments text={text} /> : textFormat === "markdown" ? <MarkdownContent text={text} /> : text}
        </div>
      ) : null}
      {body && open ? <div className="ev-prompt-body">{body}</div> : null}
    </div>
  );
}

function AgentBody({
  speaker, model, prose, proseFormat, reasoning, lifecycle, tools = [], streaming, responseId, itemId,
}: {
  speaker?: string | undefined;
  model?: string | undefined;
  prose?: ReactNode;
  proseFormat?: AgentMessage["proseFormat"] | undefined;
  reasoning?: boolean | undefined;
  lifecycle?: AgentMessage["lifecycle"] | undefined;
  tools?: ToolMessage[] | undefined;
  streaming?: boolean | undefined;
  responseId?: string | undefined;
  itemId?: string | undefined;
}): ReactNode {
  const isStreaming = lifecycle ? lifecycle === "streaming" : Boolean(streaming);
  const showCopy = !reasoning && typeof prose === "string" && (lifecycle ? lifecycle === "completed" : !streaming);
  return (
    <div className="evbody">
      <div className="ev-speaker">
        <span className={isStreaming ? "evtool-spin" : "ev-ember"} />
        {speaker || "Backend"}
        {model ? <span className="model">{model}</span> : null}
        {showCopy ? <MessageCopyButton text={prose} /> : null}
      </div>
      {tools.length > 0 ? (
        <div className="ev-tools">
          <ToolActivityGroup calls={tools} renderChanges={(t) => <ToolChanges {...t} />} />
        </div>
      ) : null}
      <LogProse prose={prose} proseFormat={proseFormat} lifecycle={lifecycle} streaming={streaming} responseId={responseId} itemId={itemId} />
    </div>
  );
}

function ActivityRow(props: ActivityMessage & { selected?: boolean | undefined; onClick?: (() => void) | undefined }): ReactNode {
  return (
    <RowFrame className={`evrow evrow--activity${props.tone === "warn" ? " warn" : ""}${props.selected ? " sel" : ""}`} at={props.at} rel={props.rel} id={props.id} onClick={props.onClick}>
      <div className="evbody">
        <div className={`evactivity ${props.variant}`}>
          <span className="evactivity-dot" />
          <span className="evactivity-label">{props.label}</span>
          <span className="evactivity-text">{props.text}</span>
        </div>
      </div>
    </RowFrame>
  );
}

function WaitRow(props: WaitMessage & { selected?: boolean | undefined; onClick?: (() => void) | undefined; onChildRun?: ((runId: string) => void) | undefined }): ReactNode {
  const links = props.childRunIds ?? [];
  return (
    <RowFrame className={`evrow evrow--wait${props.selected ? " sel" : ""}`} at={props.at} rel={props.rel} id={props.id} onClick={props.onClick}>
      <div className="evbody">
        <span>{props.text}</span>
        <span className="flow" />
        {links.length > 0 ? (
          <span className="wlinks">
            {links.map((runId) =>
              props.onChildRun ? (
                <button key={runId} className="wlink" onClick={(e) => { e.stopPropagation(); props.onChildRun?.(runId); }}>{runId}</button>
              ) : (
                <span key={runId} className="wid">{runId}</span>
              )
            )}
          </span>
        ) : props.wid ? <span className="wid">{props.wid}</span> : null}
      </div>
    </RowFrame>
  );
}

function ErrorRow(props: ErrorMessage & { selected?: boolean | undefined; onClick?: (() => void) | undefined }): ReactNode {
  return (
    <RowFrame className={`evrow evrow--error${props.severity === "warning" ? " evrow--warning" : ""}${props.selected ? " sel" : ""}`} at={props.at} rel={props.rel} id={props.id} onClick={props.onClick}>
      <div className="evbody">
        <b>{props.title}</b>
        {props.sub ? <span className="sub">{props.sub}</span> : null}
      </div>
    </RowFrame>
  );
}

function ResultRow(props: ResultMessage & { selected?: boolean | undefined; onClick?: (() => void) | undefined }): ReactNode {
  return (
    <RowFrame className={`evrow evrow--result${props.selected ? " sel" : ""}`} at={props.at} rel={props.rel} id={props.id} onClick={props.onClick}>
      <div className="evbody">
        <div className="evresult">
          <div className="evresult-hd">{props.label || "Output"}</div>
          <div className="evresult-bd"><MarkdownContent text={props.body} /></div>
        </div>
      </div>
    </RowFrame>
  );
}

export type EventRowProps = Exclude<Message, { type: "spawn" }> & {
  selected?: boolean | undefined;
  onClick?: (() => void) | undefined;
  onChildRun?: ((runId: string) => void) | undefined;
};

export function EventRow(props: EventRowProps): ReactNode {
  const sel = props.selected ? " sel" : "";
  switch (props.type) {
    case "wait": return <WaitRow {...props} />;
    case "error": return <ErrorRow {...props} />;
    case "result": return <ResultRow {...props} />;
    case "activity": return <ActivityRow {...props} />;
    case "gate_evaluation": return <GateEvaluationRow {...props} />;
    case "resolution_submission": return <ResolutionSubmissionRow {...props} />;
    case "system":
      return (
        <RowFrame className={`evrow evrow--user is-prompt is-system${sel}`} at={props.at} rel={props.rel} id={props.id} onClick={props.onClick}>
          <UserBody role="prompt" label={props.label || "System"} text={props.text} body={props.body} />
        </RowFrame>
      );
    case "user":
      return (
        <RowFrame historyKey={props.historyKey} className={`evrow evrow--user${props.role === "prompt" ? " is-prompt" : ""}${sel}`} at={props.at} rel={props.rel} id={props.id} onClick={props.onClick}>
          <UserBody role={props.role} label={props.label} text={props.text} textFormat={props.textFormat} body={props.body} />
        </RowFrame>
      );
    case "agent":
      return (
        <RowFrame historyKey={props.itemId && `agent:${props.itemId}`} className={`evrow evrow--agent${sel}`} at={props.at} rel={props.rel} id={props.id} onClick={props.onClick}>
          <AgentBody
            speaker={props.speaker} model={props.model} prose={props.prose} proseFormat={props.proseFormat}
            reasoning={props.reasoning} lifecycle={props.lifecycle} tools={props.tools} streaming={props.streaming}
            responseId={props.itemId ?? props.referenceReplyId ?? props.evt} itemId={props.itemId}
          />
        </RowFrame>
      );
    case "tool":
      return (
        <RowFrame className={`evrow evrow--tool${sel}`} at={props.at} rel={props.rel} id={props.id} onClick={props.onClick}>
          <div className="evbody"><ToolRow {...props} /></div>
        </RowFrame>
      );
  }
}

export interface EventLogProps {
  mode?: "timed" | "bare";
  className?: string;
  children?: ReactNode;
}

export function EventLog({ mode = "timed", className = "", children }: EventLogProps): ReactNode {
  return <div className={`evlog evlog--${mode}${className ? ` ${className}` : ""}`}>{children}</div>;
}
