import { useId, useState } from "react";
import { sessionGet, sessionsList } from "../api/commands";
import type { SessionView } from "../api/types";
import { AsyncView } from "../components/AsyncView";
import { EmptyState } from "../components/EmptyState";
import { MasterDetail } from "../components/MasterDetail";
import { PlainText } from "../components/PlainText";
import { useLoad } from "../hooks/useLoad";
import { t } from "../i18n/vi";
import { splitUsed } from "../state/usedNotes";
import "../styles/library.css";

function pretty(v: unknown): string {
  try {
    return JSON.stringify(v, null, 2) ?? "";
  } catch {
    return String(v);
  }
}

function Transcript({ view }: { view: SessionView }) {
  if (view.items.length === 0) return <EmptyState>{t("sessions.messagesEmpty")}</EmptyState>;
  return (
    <div className="transcript">
      {view.items.map((m, i) => (
        <article key={i} className="transcript-msg">
          <h3>{t(m.role === "user" ? "sessions.role.user" : "sessions.role.assistant")}</h3>
          {m.text && <PlainText text={m.role === "assistant" ? splitUsed(m.text).body : m.text} />}
          {m.tools.map((tool) => (
            <details key={tool.callId} className="transcript-tool">
              <summary>
                {t("sessions.toolCall", { name: tool.name })}
                {tool.isError ? ` — ${t("tool.error")}` : ""}
              </summary>
              <p className="muted">{t("tool.input")}</p>
              <PlainText text={pretty(tool.input)} />
              {tool.output !== null && (
                <>
                  <p className="muted">{t("tool.output")}</p>
                  <PlainText text={tool.output} />
                </>
              )}
            </details>
          ))}
        </article>
      ))}
    </div>
  );
}

function SessionDetail({ id, onOpenInChat }: { id: string; onOpenInChat?: (id: string) => void }) {
  const load = useLoad(() => sessionGet(id), [id]);
  return (
    <AsyncView load={load} isEmpty={() => false} empty={null}>
      {(view) => (
        <div aria-label={t("sessions.detail")}>
          <div className="pane-head">
            <h2>{view.title || t("sessions.untitled")}</h2>
            {onOpenInChat && (
              <button type="button" className="btn btn-primary" onClick={() => onOpenInChat(view.id)}>
                {t("sessions.openInChat")}
              </button>
            )}
          </div>
          <p className="muted">
            {t("sessions.model", { model: view.model })} · {t("sessions.updated", { ts: view.updatedAt })}
          </p>
          <Transcript view={view} />
        </div>
      )}
    </AsyncView>
  );
}

export function SessionsScreen({ onOpenInChat }: { onOpenInChat?: (id: string) => void } = {}) {
  const searchId = useId();
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  const q = query.trim();
  const load = useLoad(() => sessionsList(q === "" ? null : q), [q]);

  return (
    <section className="screen screen-fixed" aria-labelledby="sessions-title">
      <header className="screen-head"><h1 id="sessions-title">{t("sessions.title")}</h1></header>
      <MasterDetail
        open={open} onBack={() => setOpen(false)} backLabel={t("sessions.back")} detailKey={selected} listKey={q}
        toolbar={
          <div className="lib-toolbar">
            <label htmlFor={searchId} className="visually-hidden">{t("sessions.search")}</label>
            <input
              id={searchId} type="search" value={query} placeholder={t("sessions.search")}
              onChange={(e) => setQuery(e.target.value)}
            />
            <button type="button" className="btn" onClick={load.reload}>{t("common.refresh")}</button>
          </div>
        }
        list={
          <AsyncView load={load} isEmpty={(d) => d.length === 0} empty={<EmptyState>{t("sessions.empty")}</EmptyState>}>
            {(items) => (
              <ul className="list" aria-label={t("sessions.list")}>
                {items.map((s) => (
                  <li key={s.id}>
                    <button
                      type="button" className="list-item" aria-current={selected === s.id}
                      onClick={() => { setSelected(s.id); setOpen(true); }}
                    >
                      <strong>{s.title || t("sessions.untitled")}</strong>
                      <span className="muted">{t("sessions.count", { n: s.messageCount })} · {s.updatedAt}</span>
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </AsyncView>
        }
        detail={selected ? <SessionDetail key={selected} id={selected} onOpenInChat={onOpenInChat} /> : <p className="muted">{t("sessions.select")}</p>}
      />
    </section>
  );
}
