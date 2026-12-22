import { useId, useState, type FormEvent } from "react";
import { t } from "../i18n/vi";
import type { PendingQuestion } from "../state/agent";
import { PlainText } from "./PlainText";

export const MAX_ANSWER_CHARS = 4000;

/** The agent's ask_user question: option buttons plus a free-text answer. All model text is rendered as text. */
export function QuestionCard({
  question, onAnswer,
}: { question: PendingQuestion; onAnswer: (answer: string) => unknown }) {
  const [text, setText] = useState("");
  const inputId = useId();
  const titleId = useId();
  const errId = useId();
  const [failed, setFailed] = useState(false);
  const disabled = question.sending;

  /** Sends an answer; the typed text is kept until the call succeeds (the card unmounts then). */
  const send = async (answer: string) => {
    setFailed(false);
    try {
      if ((await onAnswer(answer)) === false) setFailed(true);
    } catch {
      setFailed(true);
    }
  };

  const submit = (ev: FormEvent) => {
    ev.preventDefault();
    const answer = text.trim();
    if (!answer || disabled) return;
    void send(answer);
  };

  return (
    <section className="question-card approval-card" role="group" aria-labelledby={titleId} data-call-id={question.callId}>
      <h3 id={titleId} className="approval-title">{t("question.title")}</h3>
      <PlainText text={question.question} label={t("question.title")} />
      {question.options.length > 0 && (
        <div className="approval-actions" role="group" aria-label={t("question.options")}>
          {question.options.map((o, i) => (
            <button key={`${i}-${o}`} type="button" className="btn" disabled={disabled} onClick={() => void send(o)}>
              {o}
            </button>
          ))}
        </div>
      )}
      <form className="field" onSubmit={submit}>
        <label htmlFor={inputId}>{t("question.input")}</label>
        <div className="field-row">
          <input
            id={inputId}
            type="text"
            autoComplete="off"
            value={text}
            maxLength={MAX_ANSWER_CHARS}
            aria-describedby={failed ? errId : undefined}
            disabled={disabled}
            placeholder={t("question.placeholder")}
            onChange={(e) => setText(e.target.value)}
          />
          <button type="submit" className="btn btn-primary" disabled={disabled || text.trim() === ""}>
            {t("question.send")}
          </button>
        </div>
        {text.length >= MAX_ANSWER_CHARS ? (
          <p className="approval-hint" role="status">{t("question.limit", { n: MAX_ANSWER_CHARS })}</p>
        ) : text.length >= MAX_ANSWER_CHARS - 200 ? (
          <p className="approval-hint">{t("question.count", { used: text.length, max: MAX_ANSWER_CHARS })}</p>
        ) : null}
      </form>
      {failed && <p id={errId} className="approval-hint" role="alert">{t("question.failed")}</p>}
      <p className="approval-hint" role="status">{disabled ? t("question.sent") : t("question.hint")}</p>
    </section>
  );
}
