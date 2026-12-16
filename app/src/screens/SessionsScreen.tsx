import { useEffect, useId, useRef, useState } from "react";
import { sessionMessages, sessionsList } from "../api/commands";
import type { SessionList } from "../api/types";
import { AsyncView } from "../components/AsyncView";
import { EmptyState } from "../components/EmptyState";
import { OfflineNotice } from "../components/OfflineNotice";
import { PlainText } from "../components/PlainText";
import { useLoad } from "../hooks/useLoad";
import { t } from "../i18n/vi";
import type { ConnStatus } from "../state/connection";
import { Loading } from "../components/Loading";
import { ErrorPanel } from "../components/ErrorPanel";

interface Props {
  status: ConnStatus;
  onOpenInChat: (sessionId: string) => void;
}

export function SessionsScreen({ status, onOpenInChat }: Props) {
  const [query, setQuery] = useState("");
  const [applied, setApplied] = useState("");
  const [selected, setSelected] = useState<string | null>(null);
  const searchId = useId();
  const list = useLoad(() => sessionsList(applied === "" ? null : applied), [applied]);
  const detail = useLoad(
    () => (selected ? sessionMessages(selected) : Promise.resolve(null)),
    [selected],
  );
  // Last good list kept in memory, shown as stale when a refresh fails.
  const lastGood = useRef<SessionList | null>(null);
  useEffect(() => {
    if (list.status === "ready") lastGood.current = list.data;
  }, [list.status, list.data]);
  const stale = list.status === "error" && list.data !== null;

  return (
    <section className="screen" aria-labelledby="sessions-title">
      <header className="screen-head">
        <h1 id="sessions-title">{t("sessions.title")}</h1>
        <form
          className="field-inline"
          role="search"
          onSubmit={(e) => {
            e.preventDefault();
            setApplied(query.trim());
          }}
        >
          <label htmlFor={searchId}>{t("sessions.search")}</label>
          <input id={searchId} type="search" value={query} onChange={(e) => setQuery(e.target.value)} />
          <button type="submit" className="btn">{t("common.search")}</button>
        </form>
      </header>
      {status === "offline" && <OfflineNotice />}
      <p className="muted">{t("sessions.cliWarning")}</p>
      <div className="split">
        <div className="split-list" aria-label={t("sessions.list")}>
          {stale && <p className="notice notice-warn" role="status">{t("common.staleData")}</p>}
          <AsyncView
            load={list}
            isEmpty={(d) => d.items.length === 0}
            empty={<EmptyState>{t("sessions.empty")}</EmptyState>}
          >
            {(d) => (
              <>
                {d.warnings.map((w, i) => <p key={i} className="muted">{w}</p>)}
                <p className="muted">{t("sessions.source", { src: t(`common.source.${d.dataSource}`) })}</p>
                <ul className="list">
                  {d.items.map((s) => (
                    <li key={s.id}>
                      <button
                        type="button"
                        className="list-item"
                        aria-current={selected === s.id ? "true" : undefined}
                        onClick={() => setSelected(s.id)}
                      >
                        <strong>{s.title ?? t("sessions.untitled")}</strong>
                        <span className="muted">
                          {s.messageCount !== null && t("sessions.count", { n: s.messageCount })}
                          {s.updatedAt && ` · ${t("sessions.updated", { ts: s.updatedAt })}`}
                        </span>
                      </button>
                    </li>
                  ))}
                </ul>
              </>
            )}
          </AsyncView>
        </div>
        <div className="split-detail" aria-label={t("sessions.detail")}>
          {!selected && <EmptyState>{t("sessions.select")}</EmptyState>}
          {selected && detail.status === "loading" && <Loading />}
          {selected && detail.status === "error" && <ErrorPanel error={detail.error} onRetry={detail.reload} />}
          {selected && detail.status === "ready" && detail.data && (
            <>
              <button type="button" className="btn btn-primary" onClick={() => onOpenInChat(selected)}>
                {t("sessions.openInChat")}
              </button>
              {detail.data.items.length === 0 && <EmptyState>{t("sessions.messagesEmpty")}</EmptyState>}
              {detail.data.items.map((m, i) => (
                <article key={i} className={`msg msg-${m.role}`}>
                  <h2 className="msg-role">{m.role}</h2>
                  <PlainText text={m.content} />
                </article>
              ))}
            </>
          )}
        </div>
      </div>
    </section>
  );
}
