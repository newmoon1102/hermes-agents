import { useState } from "react";

/** Open state of a strip that opens when a run starts and folds when it ends; the user can toggle it in between. */
export function useRunDisclosure(running: boolean): [boolean, () => void] {
  const [prev, setPrev] = useState(running);
  const [open, setOpen] = useState(running);
  if (prev !== running) {
    setPrev(running);
    setOpen(running);
  }
  return [open, () => setOpen((v) => !v)];
}
