import { useId, useState } from "react";
import type { ApprovalChoice, CommandError } from "../api/types";
import { ErrorPanel } from "../components/ErrorPanel";
import { PlainText } from "../components/PlainText";
import { t, toCommandError, type ViKey } from "../i18n/vi";
import type { useTasks } from "../hooks/useTasks";
import { isTerminal, type TaskItem } from "../state/tasks";

type Tasks = ReturnType<typeof useTasks>;

interface Props {
  tasks: Tasks;
  /** Tasks run on Hermes; with the Claude provider selected the screen only explains that. */
  hermesEnabled: boolean;
  offline: boolean;
}

const CHOICE_KEY: Record<string, ViKey> = {
  once: "tasks.approval.once",
  session: "tasks.approval.session",
  always: "tasks.approval.always",
  deny: "tasks.approval.deny",
};

function TaskCard({ task, tasks, onError }: { task: TaskItem; tasks: Tasks; onError: (e: CommandError) => void }) {
  const done = isTerminal(task.phase);
  const run = (p: Promise<unknown>) => p.catch((e: unknown) => onError(toCommandError(e)));
  const a = task.approval;
  return (
    <article className="task" aria-label={task.input.slice(0, 60)}>
      <header className="task-head">
        <span className={`badge badge-${task.phase}`}>{t(`tasks.phase.${task.phase}`)}</span>
        <strong className="task-title">{task.input}</strong>
        {!done && task.phase !== "starting" && (
          <button type="button" className="btn btn-danger" disabled={task.phase === "stopping"} onClick={() => void run(tasks.stop(task.runId))}>
            {t("tasks.stop")}
          </button>
        )}
      </header>

      {a && (
        <div className="panel" role="alert">
          <p className="panel-title">{t("tasks.approval.title")}</p>
          {a.description && <p>{a.description}</p>}
          {a.command && <pre className="code"><PlainText text={a.command} /></pre>}
          <div className="actions">
            {a.choices.map((c) => (
              <button
                key={c}
                type="button"
                className={c === "deny" ? "btn btn-danger" : "btn"}
                onClick={() => void run(tasks.approve(task.runId, c as ApprovalChoice, a.requestId))}
              >
                {CHOICE_KEY[c] ? t(CHOICE_KEY[c]) : c}
              </button>
            ))}
          </div>
          {a.choices.includes("always") && <p className="muted">{t("tasks.approval.warnAlways")}</p>}
        </div>
      )}

      {task.steps.length > 0 ? (
        <details open={!done}>
          <summary>{t("tasks.steps")} ({task.steps.length})</summary>
          <ol className="steps">
            {task.steps.map((s) => (
              <li key={s.id} className={`step step-${s.status}`}>
                {s.kind === "tool" ? (
                  <>
                    <code>{s.tool}</code> <span className="muted">· {t(`tasks.step.${s.status}`)}{s.duration !== null ? ` · ${s.duration.toFixed(1)}s` : ""}</span>
                    {s.preview && <div className="muted"><PlainText text={s.preview} /></div>}
                  </>
                ) : (
                  <PlainText text={s.preview} />
                )}
              </li>
            ))}
          </ol>
        </details>
      ) : (
        !done && <p className="muted">{t("tasks.noSteps")}</p>
      )}

      {!done && task.output && (
        <section aria-label={t("tasks.progress")} aria-busy="true">
          <h3>{t("tasks.progress")}</h3>
          <PlainText text={task.output} />
        </section>
      )}
      {task.finalOutput && (
        <section aria-label={t("tasks.result")}>
          <h3>{t("tasks.result")}</h3>
          <PlainText text={task.finalOutput} />
        </section>
      )}
      {task.error && <p className="field-error" role="status">{t("tasks.error", { text: task.error })}</p>}
      {task.streamError && !done && (
        <div className="notice" role="status">
          <p>{t("tasks.streamLost")}</p>
          <button type="button" className="btn" onClick={() => void run(tasks.refresh(task.runId))}>{t("tasks.refresh")}</button>
        </div>
      )}
    </article>
  );
}

export function TasksScreen({ tasks, hermesEnabled, offline }: Props) {
  const inputId = useId();
  const [text, setText] = useState("");
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);

  const submit = async () => {
    const v = text.trim();
    if (!v || starting) return;
    setStarting(true);
    setError(null);
    try {
      await tasks.start(v, null);
      setText("");
    } catch (e) {
      setError(toCommandError(e));
    } finally {
      setStarting(false);
    }
  };

  const list = tasks.state.tasks;
  return (
    <section className="screen" aria-labelledby="tasks-title">
      <header className="screen-head">
        <h1 id="tasks-title">{t("tasks.title")}</h1>
        {list.some((x) => isTerminal(x.phase)) && (
          <button type="button" className="btn" onClick={tasks.clear}>{t("tasks.clear")}</button>
        )}
      </header>
      <p className="muted">{t("tasks.intro")}</p>
      {!hermesEnabled ? (
        <p className="notice" role="status">{t("tasks.needsHermes")}</p>
      ) : (
        <form
          className="composer"
          onSubmit={(e) => {
            e.preventDefault();
            void submit();
          }}
        >
          <label htmlFor={inputId} className="visually-hidden">{t("tasks.input")}</label>
          <textarea
            id={inputId}
            rows={4}
            value={text}
            placeholder={t("tasks.placeholder")}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
                e.preventDefault();
                void submit();
              }
            }}
          />
          <div className="composer-actions">
            {offline && <span className="muted">{t("chat.offlineSend")}</span>}
            <button type="submit" className="btn btn-primary" disabled={starting || offline || text.trim() === ""}>
              {starting ? t("tasks.starting") : t("tasks.start")}
            </button>
          </div>
        </form>
      )}
      {error && <ErrorPanel error={error} />}
      <div role="region" aria-label={t("tasks.list")}>
        {list.length === 0 && <p className="empty-hint">{t("tasks.empty")}</p>}
        {list.map((task) => (
          <TaskCard key={task.runId} task={task} tasks={tasks} onError={setError} />
        ))}
      </div>
    </section>
  );
}
