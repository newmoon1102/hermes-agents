import { useId } from "react";
import { useRunDisclosure } from "../hooks/useRunDisclosure";
import { t } from "../i18n/vi";
import type { SubAgentInfo } from "../state/agent";

/** Collapsible strip with the sub agents of the current run; renders nothing when there are none. Text only. */
export function AgentsPanel({ agents, running = true }: { agents: SubAgentInfo[]; running?: boolean }) {
  const [open, toggle] = useRunDisclosure(running);
  const bodyId = useId();
  const sumId = useId();
  if (agents.length === 0) return null;
  return (
    <section className="strip agents-panel" aria-label={t("agents.title")} data-testid="agents-panel">
      <button
        type="button"
        className="btn strip-head"
        aria-expanded={open}
        aria-controls={open ? bodyId : undefined}
        aria-label={open ? t("agents.collapse") : t("agents.expand")}
        aria-describedby={sumId}
        onClick={toggle}
      >
        <span id={sumId}>{t("agents.title")} {agents.length}</span>
      </button>
      {open && (
        <ul id={bodyId} className="strip-list agents-list" aria-label={t("agents.title")} tabIndex={0}>
          {agents.map((a) => (
            <li key={a.agentId} className={`agents-item agents-${a.state}`} data-state={a.state}>
              <span className="agents-name">{a.name}</span>{" "}
              <span className="chip agents-chip">{t(`agents.state.${a.state}`)}</span>{" "}
              <span className="muted">{t("agents.rounds", { n: a.rounds })}</span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
