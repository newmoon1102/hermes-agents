import { t } from "../i18n/vi";
import { sizeText, type PendingFile } from "../state/attachments";
import type { ViewAttachment } from "../api/types";

const ICON: Record<ViewAttachment["kind"], string> = { image: "🖼", pdf: "📕", text: "📄" };

/** Files waiting to be sent: a chip each, with a thumbnail for images and a button to take it out. */
export function PendingChips({ files, onRemove, disabled }: { files: PendingFile[]; onRemove: (id: number) => void; disabled: boolean }) {
  if (files.length === 0) return null;
  return (
    <ul className="attach-strip" aria-label={t("attach.list")}>
      {files.map((f) => (
        <li key={f.id} className="attach-chip" data-kind={f.kind}>
          {f.preview
            ? <img className="attach-thumb" src={f.preview} alt="" />
            : <span className="attach-icon" aria-hidden="true">{ICON[f.kind]}</span>}
          <span className="attach-name" title={f.name}>{f.name}</span>
          <span className="attach-size">{sizeText(f.size)}</span>
          <button type="button" className="attach-x" disabled={disabled} aria-label={t("attach.remove", { name: f.name })} onClick={() => onRemove(f.id)}>×</button>
        </li>
      ))}
    </ul>
  );
}

/** The files of a sent message, under its text: names only (the bytes stay in the session file). */
export function SentChips({ files }: { files: ViewAttachment[] }) {
  return (
    <ul className="attach-strip attach-sent" aria-label={t("attach.list")}>
      {files.map((f, i) => (
        <li key={`${i}-${f.name}`} className="attach-chip" data-kind={f.kind} title={t(`attach.kind.${f.kind}` as "attach.kind.text")}>
          <span className="attach-icon" aria-hidden="true">{ICON[f.kind]}</span>
          <span className="attach-name">{f.name}</span>
        </li>
      ))}
    </ul>
  );
}
