export const ASSISTANT_RESPONSE_SELECTOR =
  "[data-local-chat-assistant-response-id]";

export const TRANSCRIPT_COMMENTS_ATTRIBUTE = "data-transcript-comments";

export interface TextSelectionAnchor {
  responseId: string;
  itemId: string | null;
  quote: string;
  contextBefore: string;
  contextAfter: string;
}

export interface PendingTextComment extends TextSelectionAnchor {
  kind: "text";
  id: string;
  body: string;
}

export type DiffCommentHome =
  | { kind: "worktree"; wholeBranch: boolean; comparisonIdentity?: string }
  | { kind: "tool_call"; toolUseId: string; toolName?: string };

export interface DiscussionCommentOrigin extends TextSelectionAnchor {
  id: string;
}

/** A line comment on a diff attached to path, side and line range of its home patch. */
export interface PendingDiffComment {
  selectionCode?: string;
  discussion?: DiscussionCommentOrigin;
  kind: "diff";
  id: string;
  body: string;
  home: DiffCommentHome;
  path: string;
  side: "new" | "old";
  startLine: number;
  endLine: number;
  hunk: string;
  outdated: boolean;
}

/** A GitHub review thread, alone or with one private discussion, attached to the composer. */
export interface PendingGithubThreadComment {
  kind: "github_thread";
  id: string;
  body: string;
  githubThreadId: string;
  discussionId: string | null;
  path: string;
  side: "new" | "old";
  startLine: number | null;
  endLine: number | null;
  code: string;
  author: string | null;
  comments: readonly { author: string; body: string }[];
  turns: readonly { role: "user" | "assistant"; text: string }[];
}

/** A pending comment on code: a diff line comment or a GitHub thread. */
export type PendingCodeComment =
  | PendingDiffComment
  | PendingGithubThreadComment;

export type PendingComment = PendingTextComment | PendingCodeComment;

/** The transcript text a comment quotes: its own, or its discussion's reply. */
export function transcriptQuote(
  comment: PendingComment
): TextSelectionAnchor | null {
  if (comment.kind === "text") return comment;
  return comment.kind === "diff" ? (comment.discussion ?? null) : null;
}

const CONTEXT_LENGTH = 80;
const ENTRY_INDENT = "   ";
const PUNCTUATION = /[\p{P}\p{S}]/u;
const HUNK_HEADER = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(.*)$/;
const REPLY_CONTEXT_ROWS = 3;

const elementFor = (node: Node): Element | null =>
  node.nodeType === Node.ELEMENT_NODE ? (node as Element) : node.parentElement;

const responseFor = (node: Node): HTMLElement | null =>
  elementFor(node)?.closest<HTMLElement>(ASSISTANT_RESPONSE_SELECTOR) ?? null;

function contextAroundQuote(
  response: HTMLElement,
  range: Range,
  quote: string
): { contextBefore: string; contextAfter: string } {
  const startParagraph = elementFor(range.startContainer)?.closest("p");
  const endParagraph = elementFor(range.endContainer)?.closest("p");
  const contextElement =
    startParagraph && startParagraph === endParagraph ? startParagraph : response;
  const text = contextElement.textContent ?? "";
  const prefixRange = range.cloneRange();
  prefixRange.selectNodeContents(contextElement);
  prefixRange.setEnd(range.startContainer, range.startOffset);
  const quoteIndex = prefixRange.toString().length;
  if (text.slice(quoteIndex, quoteIndex + quote.length) !== quote)
    return { contextBefore: "", contextAfter: "" };
  return {
    contextBefore: text.slice(Math.max(0, quoteIndex - CONTEXT_LENGTH), quoteIndex),
    contextAfter: text.slice(
      quoteIndex + quote.length,
      quoteIndex + quote.length + CONTEXT_LENGTH
    ),
  };
}

function ownedResponse(range: Range, transcript: HTMLElement) {
  const response = responseFor(range.startContainer);
  if (
    !response ||
    response !== responseFor(range.endContainer) ||
    !transcript.contains(response)
  )
    return null;
  const owner = response.closest(`[${TRANSCRIPT_COMMENTS_ATTRIBUTE}]`);
  return owner && owner !== transcript ? null : response;
}

/** Resolve a browser text selection to one completed assistant response. */
export function textSelectionToAnchor(
  selection: Selection | null,
  transcript: HTMLElement
): TextSelectionAnchor | null {
  if (!selection || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  const startResponse = ownedResponse(range, transcript);
  if (!startResponse) return null;
  const quote = selection.toString();
  if (!quote.trim()) return null;
  const responseId = startResponse.dataset.localChatAssistantResponseId;
  if (!responseId) return null;
  return {
    responseId,
    itemId: startResponse.dataset.localChatAssistantItemId || null,
    quote,
    ...contextAroundQuote(startResponse, range, quote),
  };
}

const flatten = (text: string): string => text.replace(/\s+/g, " ");

function leadingContext(text: string): string {
  const flat = flatten(text);
  if (!flat.trim()) return "";
  const cut = flat.indexOf(" ");
  return flat.length >= CONTEXT_LENGTH && cut >= 0
    ? `…${flat.slice(cut + 1)}`
    : flat.trimStart();
}

function trailingContext(text: string): string {
  const flat = flatten(text);
  if (!flat.trim()) return "";
  const cut = flat.lastIndexOf(" ");
  return flat.length >= CONTEXT_LENGTH && cut >= 0
    ? `${flat.slice(0, cut)}…`
    : flat.trimEnd();
}

function emphasize(line: string): string {
  const core = line.trim();
  if (!core || core.includes("**")) return line;
  const lead = line.slice(0, line.indexOf(core));
  const tail = line.slice(lead.length + core.length);
  return `${lead}**${core}**${tail}`;
}

const isPunctuation = (char: string | undefined) =>
  char !== undefined && PUNCTUATION.test(char);
const isWordChar = (char: string | undefined) =>
  char !== undefined && !/\s/.test(char) && !isPunctuation(char);

function joinAtSelectionEdge(left: string, right: string): string {
  const opens = right.startsWith("**") && isPunctuation(right[2]);
  const closes = left.endsWith("**") && isPunctuation(left.at(-3));
  const gap =
    (opens && isWordChar(left.at(-1))) || (closes && isWordChar(right[0]));
  return gap ? `${left} ${right}` : `${left}${right}`;
}

function quotedSelection(comment: PendingTextComment): string[] {
  const lines = comment.quote
    .replace(/\r\n?/g, "\n")
    .replace(/^\n+|\n+$/g, "")
    .split("\n")
    .map(emphasize);
  const last = lines.length - 1;
  lines[0] = joinAtSelectionEdge(
    leadingContext(comment.contextBefore),
    lines[0] ?? ""
  );
  lines[last] = joinAtSelectionEdge(
    lines[last] ?? "",
    trailingContext(comment.contextAfter)
  );
  return lines.map((line) => (line.trim() ? `> ${line}` : ">"));
}

const indent = (lines: readonly string[]): string[] =>
  lines.map((line) => (line ? `${ENTRY_INDENT}${line}` : ""));

function replyLines(body: string): string[] {
  const reply = body.trim();
  return reply ? ["", ...reply.split("\n")] : [];
}

function fenceFor(code: string): string {
  const longestRun = Math.max(
    0,
    ...(code.match(/`+/g) ?? []).map((run) => run.length)
  );
  return "`".repeat(Math.max(3, longestRun + 1));
}

function textCommentEntry(comment: PendingTextComment, number: number): string {
  return [
    `${String(number)}. Selected text:`,
    ...indent([...quotedSelection(comment), ...replyLines(comment.body)]),
  ].join("\n");
}

/** The label a message and a chip give the patch a diff comment lives on. */
export function diffCommentHomeLabel(comment: PendingDiffComment): string {
  if (comment.discussion) return "Discussion";
  if (comment.home.kind === "worktree") return "All Changes";
  const name = comment.home.toolName?.trim();
  return name ? `Tool call ${name} ${comment.path}` : `Tool call ${comment.path}`;
}

/** `path:start[-end]` for a comment on code. */
export function diffCommentLocation(
  comment: Pick<PendingCodeComment, "path" | "startLine" | "endLine">
): string {
  return `${comment.path}${lineRangeSuffix(comment)}`;
}

/** `:12` or `:12-14`; empty for a comment on a whole file. */
export function lineRangeSuffix({
  startLine,
  endLine,
}: Pick<PendingCodeComment, "startLine" | "endLine">): string {
  if (startLine === null || endLine === null) return "";
  return endLine === startLine
    ? `:${String(startLine)}`
    : `:${String(startLine)}-${String(endLine)}`;
}

interface HunkRowInfo {
  text: string;
  oldLine: number;
  newLine: number;
  counts: boolean;
}

function parseHunkRows(match: RegExpExecArray, rest: readonly string[]): HunkRowInfo[] {
  let oldLine = Number(match[1]) + (match[2] === "0" ? 1 : 0);
  let newLine = Number(match[3]) + (match[4] === "0" ? 1 : 0);
  return rest.map((text) => {
    const sign = text[0];
    const row = { text, oldLine, newLine, counts: sign !== "\\" };
    if (sign === " " || sign === "-") oldLine++;
    if (sign === " " || sign === "+") newLine++;
    return row;
  });
}

function sliceStartIndex(rows: readonly HunkRowInfo[], first: number): number {
  let from = first;
  for (let kept = 0; from > 0 && kept < REPLY_CONTEXT_ROWS; ) {
    from--;
    if (rows.at(from)?.counts) kept++;
  }
  while (from > 0 && !rows.at(from)?.counts) from--;
  return from;
}

/** The captured hunk cut down to the selected rows and a few rows before them. */
export function replyHunk(comment: PendingDiffComment): string {
  const [header = "", ...rest] = comment.hunk.split("\n");
  const match = HUNK_HEADER.exec(header);
  if (!match) return comment.hunk;
  const rows = parseHunkRows(match, rest);
  const oldSide = comment.side === "old";
  const first = rows.findIndex(
    (r) => r.counts && r.text[0] !== (oldSide ? "+" : "-") && (oldSide ? r.oldLine : r.newLine) === comment.startLine
  );
  if (first < 0) return comment.hunk;
  const slice = rows.slice(sliceStartIndex(rows, first));
  const firstRow = slice.at(0);
  if (!firstRow) return comment.hunk;
  const oldCount = slice.filter((r) => r.counts && r.text[0] !== "+").length;
  const newCount = slice.filter((r) => r.counts && r.text[0] !== "-").length;
  const range = (start: number, count: number) => `${String(count === 0 ? start - 1 : start)},${String(count)}`;
  return [
    `@@ -${range(firstRow.oldLine, oldCount)} +${range(firstRow.newLine, newCount)} @@${match.at(5) ?? ""}`,
    ...slice.map((row) => row.text),
  ].join("\n");
}

function diffCommentEntry(comment: PendingDiffComment, number: number): string {
  const hunk = replyHunk(comment);
  const fence = fenceFor(hunk);
  const heading = `${String(number)}. ${codeCommentHeading(comment)}${comment.outdated ? " [outdated]" : ""}`;
  return [
    heading,
    ...indent([
      `${fence}diff`,
      ...hunk.split("\n"),
      fence,
      ...discussionLines(comment.discussion),
      ...replyLines(comment.body),
    ]),
  ].join("\n");
}

const discussionLines = (origin: DiscussionCommentOrigin | undefined): string[] =>
  origin ? ["", `From discussion ${origin.id}:`, ...quoted("", origin.quote)] : [];

/** `<where> · path:lines (side)`: a code comment's heading everywhere it shows. */
export function codeCommentHeading(comment: PendingCodeComment): string {
  const home =
    comment.kind === "diff"
      ? diffCommentHomeLabel(comment)
      : comment.author === null
        ? "GitHub thread"
        : `GitHub thread from ${comment.author}`;
  return `${home} · ${diffCommentLocation(comment)} (${comment.side})`;
}

function quoted(lead: string, text: string): string[] {
  return text
    .trim()
    .split("\n")
    .map((line, index) => {
      const content = index === 0 ? `${lead}${line}` : line;
      return content ? `> ${content}` : ">";
    });
}

function githubThreadEntry(
  comment: PendingGithubThreadComment,
  number: number
): string {
  const fence = fenceFor(comment.code);
  const thread = comment.comments.flatMap(({ author, body }) =>
    quoted(`**${author}:** `, body)
  );
  const discussion = comment.turns.map(
    ({ role, text }) => `**${role === "user" ? "You" : "Assistant"}:** ${text.trim()}`
  );
  const text = [
    ...(thread.length ? ["GitHub thread:", ...thread] : []),
    ...(discussion.length ? ["", "Private discussion:", ...discussion] : []),
    ...(comment.body.trim() ? ["", comment.body.trim()] : []),
  ]
    .join("\n")
    .trim();
  return [
    `${String(number)}. ${codeCommentHeading(comment)}`,
    ...indent([
      ...(comment.code ? [`${fence}diff`, ...comment.code.split("\n"), fence] : []),
      ...replyLines(text),
    ]),
  ].join("\n");
}

function commentsHeading(comments: readonly PendingComment[]): string {
  const hasText = comments.some((c) => c.kind === "text");
  const hasDiff = comments.some((c) => c.kind !== "text");
  if (hasText && hasDiff)
    return "Comments on the previous response and on the worktree changes";
  return hasDiff
    ? "Review comments on the worktree changes"
    : "Comments on the previous response";
}

/** Format pending comments as one readable message for the text send API. */
export function formatTextCommentsForReply(
  comments: readonly PendingComment[],
  followUp: string
): string {
  const sections = comments.map((comment, index) =>
    comment.kind === "diff"
      ? diffCommentEntry(comment, index + 1)
      : comment.kind === "github_thread"
        ? githubThreadEntry(comment, index + 1)
        : textCommentEntry(comment, index + 1)
  );
  const message = [`${commentsHeading(comments)}:\n\n${sections.join("\n\n")}`];
  if (followUp.trim()) message.push(`Follow-up:\n${followUp.trim()}`);
  return message.join("\n\n");
}
