/** Renders untrusted text as text only (never as HTML). */
export function PlainText({ text, label }: { text: string; label?: string }) {
  return (
    <pre className="plain" tabIndex={0} aria-label={label}>
      {text}
    </pre>
  );
}
