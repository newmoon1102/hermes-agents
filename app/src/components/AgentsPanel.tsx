import { t } from "../i18n/vi";
import type { SubAgentInfo } from "../state/agent";

/** Small list of the sub agents of the current run; renders nothing when there are none. Text only. */
export function AgentsPanel({ agents }: { agents: SubAgentInfo[] }) {
  if (agents.length === 0) return null;
  return (
    <section className="agents-panel" aria-labelledby="agents-title" data-testid="agents-panel">
      <h2 id="agents-title" className="agents-title">{t("agents.title")}</h2>
      <ul className="agents-list" aria-label={t("agents.title")}>
        {agents.map((a) => (
          <li key={a.agentId} className={`agents-item agents-${a.state}`} data-state={a.state}>
            <span className="agents-name">{a.name}</span>{" "}
            <span className="chip agents-chip">{t(`agents.state.${a.state}`)}</span>{" "}
            <span className="muted">{t("agents.rounds", { n: a.rounds })}</span>
          </li>
        ))}
      </ul>
    </section>
  );
}
