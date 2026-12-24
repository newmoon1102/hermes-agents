import type { ReactNode } from "react";
import type { ApprovalDecision, CommandError } from "../api/types";
import { t } from "../i18n/vi";
import { orphanApprovals, type AgentState, type ChatItem } from "../state/agent";
import { AgentsPanel } from "./AgentsPanel";
import { ApprovalCard } from "./ApprovalCard";
import { MessageText } from "./MessageText";
import { QuestionCard } from "./QuestionCard";
import { TodoPanel } from "./TodoPanel";
import { ToolCard } from "./ToolCard";

export interface ErrorView { text: string; detail: string | null }

export interface RunTimelineProps {
  /** The part of the agent state (useAgent) that the transcript shows. */
  run: Pick<AgentState, "items" | "approvals" | "question" | "error">;
  onApprove: (callId: string, decision: ApprovalDecision) => void;
  /** Resolves false when the answer was not accepted; the card then keeps the typed text. */
  onAnswer: (callId: string, text: string) => Promise<boolean>;
  /** Shown while there is nothing to display. */
  emptyContent?: ReactNode;
  /** Shown after the last entry. */
  endContent?: ReactNode;
  /** Wording of the error bubble. */
  describeError?: (e: CommandError) => ErrorView;
}

const defaultError = (e: CommandError): ErrorView => ({ text: t("chat.errorBubble", { message: e.message }), detail: e.detail ?? null });

/** Tool-only stretches between two assistant texts do not repeat the visible "Agent" label. */
function labelledItems(items: ChatItem[]): Set<number> {
  const labelled = new Set<number>();
  let inTurn = false;
  for (const it of items) {
    if (it.kind === "user") inTurn = false;
    else if (it.kind === "assistant" && !inTurn) {
      inTurn = true;
      labelled.add(it.id);
    }
  }
  return labelled;
}

/** Transcript of one agent run: messages, tool cards, approval and question cards, error. The caller owns the scroll area. */
export function RunTimeline({ run, onApprove, onAnswer, emptyContent, endContent, describeError = defaultError }: RunTimelineProps) {
  const { items, approvals, question } = run;
  const orphans = orphanApprovals(run);
  const labelled = labelledItems(items);
  const error = run.error ? describeError(run.error) : null;
  const empty = items.length === 0 && orphans.length === 0 && !question && !error;

  return (
    <div className={empty ? "chat-col chat-col-empty" : "chat-col"}>
      {empty && emptyContent}
      {items.map((it) => {
        if (it.kind === "tool") {
          const ap = approvals[it.callId];
          return (
            <div key={it.id} className="tool-entry">
              <ul className="tool-list" aria-label={t("tool.timeline")}>
                <ToolCard tool={it} />
              </ul>
              {ap && <ApprovalCard approval={ap} onDecide={(d) => onApprove(ap.callId, d)} />}
            </div>
          );
        }
        if (it.kind === "summary") {
          return (
            <details key={it.id} className="msg msg-summary" data-testid="summary-note">
              <summary>{t("chat.summary")}</summary>
              <MessageText text={it.text} />
            </details>
          );
        }
        const user = it.kind === "user";
        return (
          <article key={it.id} className={`msg ${user ? "msg-user" : "msg-assistant"}`} aria-busy={!user && it.streaming}>
            <p className={labelled.has(it.id) ? "msg-role" : "msg-role visually-hidden"}>
              {user ? t("chat.role.user") : t("chat.role.assistant")}
            </p>
            <MessageText text={it.text} markdown={!user} />
          </article>
        );
      })}
      {orphans.map((ap) => (
        <ApprovalCard key={ap.callId} approval={ap} onDecide={(d) => onApprove(ap.callId, d)} />
      ))}
      {question && (
        <QuestionCard key={question.callId} question={question} onAnswer={(a) => onAnswer(question.callId, a)} />
      )}
      {error && (
        <div className="msg bubble-error" role="alert">
          <p>{error.text}</p>
          {error.detail && <p className="error-detail" data-testid="error-detail">{error.detail}</p>}
        </div>
      )}
      {endContent}
    </div>
  );
}

/** The todo and sub agent strips of a run; they sit outside the scrolling transcript. */
export function RunStrips({ run, running }: { run: Pick<AgentState, "todos" | "subAgents">; running: boolean }) {
  return (
    <div className="strips">
      <TodoPanel items={run.todos} running={running} />
      <AgentsPanel agents={run.subAgents} running={running} />
    </div>
  );
}
