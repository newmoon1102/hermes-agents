import type { SkillInfo } from "../api/types";
import { t } from "../i18n/vi";

export function slashOptionId(listId: string, index: number): string {
  return `${listId}-opt-${index}`;
}

/** Presentational popup listing skills; names and descriptions are rendered as plain text. */
export function SkillSlashMenu(
  { listId, items, activeIndex, onPick }: {
    listId: string;
    items: SkillInfo[];
    activeIndex: number;
    onPick: (name: string) => void;
  },
) {
  if (items.length === 0) {
    return <p className="slash-menu slash-none" role="status">{t("skills.slash.none")}</p>;
  }
  return (
    <ul id={listId} className="slash-menu" role="listbox" aria-label={t("skills.slash.label")}>
      {items.map((s, i) => (
        <li
          key={s.name}
          id={slashOptionId(listId, i)}
          role="option"
          aria-selected={i === activeIndex}
          className={i === activeIndex ? "slash-option active" : "slash-option"}
          // mouseDown keeps the textarea focused; the pick happens on click
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => onPick(s.name)}
        >
          <span className="slash-name">/{s.name}</span>
          {s.description && <span className="slash-desc">{s.description.split("\n")[0]}</span>}
        </li>
      ))}
    </ul>
  );
}
