import { Markdown } from "./Markdown";

/**
 * Untrusted message text in the reading font. The user's own words stay plain text (as typed); text written by the
 * agent is shown as rendered Markdown. Either way it is built from React elements, never from HTML. Not a tab stop.
 */
export function MessageText({ text, markdown = false }: { text: string; markdown?: boolean }) {
  return markdown ? <Markdown text={text} /> : <div className="msg-text">{text}</div>;
}
