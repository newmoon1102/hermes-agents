/** Untrusted message text in the reading font, wrapped, as text only (never as HTML). Not a tab stop: it does not scroll. */
export function MessageText({ text }: { text: string }) {
  return <div className="msg-text">{text}</div>;
}
