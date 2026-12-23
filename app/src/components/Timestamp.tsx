/** An ISO timestamp that may break before its time, so that a table column can get narrow. */
export function Timestamp({ value }: { value: string }) {
  const i = value.indexOf("T");
  return i < 0 ? value : <>{value.slice(0, i + 1)}<wbr />{value.slice(i + 1)}</>;
}
