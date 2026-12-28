// Files the user attaches to a message. The backend is the judge (it reads the bytes); these checks only
// give an early, friendly answer and keep the window light.
import { bytesToBase64 } from "../api/base64";
import { readBytes } from "../api/readFile";
import type { AttachmentInput, Provider, ViewAttachment } from "../api/types";

export const MAX_FILES = 5;
export const MAX_IMAGE_BYTES = 5 * 1024 * 1024;
export const MAX_PDF_BYTES = 10 * 1024 * 1024;
export const MAX_TEXT_BYTES = 200 * 1024;
export const MAX_OFFICE_BYTES = 10 * 1024 * 1024;
export const MAX_TOTAL_BYTES = 12 * 1024 * 1024;

export type FileKind = ViewAttachment["kind"];

export interface PendingFile {
  id: number;
  name: string;
  size: number;
  kind: FileKind;
  dataBase64: string;
  /** Object URL of a small preview (images only; revoked when the file is removed). */
  preview?: string;
}

export type AttachProblem =
  | { code: "tooMany" }
  | { code: "tooBig"; name: string; limit: number }
  | { code: "total" }
  | { code: "noMedia"; name: string }
  | { code: "unreadable"; name: string };

const IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/** A first guess from the browser's file type and the name; the backend decides from the bytes. */
export function guessKind(file: { name: string; type: string }): FileKind {
  if (IMAGE_TYPES.includes(file.type) || /\.(png|jpe?g|gif|webp)$/i.test(file.name)) return "image";
  if (file.type === "application/pdf" || /\.pdf$/i.test(file.name)) return "pdf";
  return "text";
}

/** Word, Excel and PowerPoint files are sent as they are; the backend takes their text out. */
const OFFICE = /\.(docx|docm|xlsx|xlsm|pptx|pptm|doc|xls|ppt)$/i;

export function limitOf(kind: FileKind, name = ""): number {
  if (OFFICE.test(name)) return MAX_OFFICE_BYTES;
  return kind === "image" ? MAX_IMAGE_BYTES : kind === "pdf" ? MAX_PDF_BYTES : MAX_TEXT_BYTES;
}

/** What to keep out of one pick: the first problem found, or null. FPT has no image or PDF input. */
export function firstProblem(current: PendingFile[], incoming: File[], provider: Provider): AttachProblem | null {
  if (current.length + incoming.length > MAX_FILES) return { code: "tooMany" };
  let total = current.reduce((n, f) => n + f.size, 0);
  for (const f of incoming) {
    const kind = guessKind(f);
    if (provider === "fpt" && kind !== "text") return { code: "noMedia", name: f.name };
    if (f.size > limitOf(kind, f.name)) return { code: "tooBig", name: f.name, limit: limitOf(kind, f.name) };
    total += f.size;
  }
  return total > MAX_TOTAL_BYTES ? { code: "total" } : null;
}

let nextId = 1;

/** Read the files (after `firstProblem` accepted them). */
export async function readPending(files: File[]): Promise<PendingFile[] | AttachProblem> {
  const out: PendingFile[] = [];
  for (const f of files) {
    let bytes: Uint8Array;
    try {
      bytes = await readBytes(f);
    } catch {
      return { code: "unreadable", name: f.name };
    }
    const kind = guessKind(f);
    let preview: string | undefined;
    if (kind === "image" && typeof URL.createObjectURL === "function") {
      try {
        preview = URL.createObjectURL(f);
      } catch {
        preview = undefined; // no thumbnail; the chip shows an icon instead
      }
    }
    out.push({ id: nextId++, name: f.name || "image", size: bytes.length, kind, dataBase64: bytesToBase64(bytes), ...(preview ? { preview } : {}) });
  }
  return out;
}

export function release(f: PendingFile): void {
  if (f.preview && typeof URL.revokeObjectURL === "function") URL.revokeObjectURL(f.preview);
}

export const toInputs = (files: PendingFile[]): AttachmentInput[] => files.map((f) => ({ name: f.name, dataBase64: f.dataBase64 }));
export const toShown = (files: PendingFile[]): ViewAttachment[] => files.map((f) => ({ name: f.name, kind: f.kind }));

/** Disk sizes in the storage section: bytes up to GB, one decimal from MB. */
export function storageSizeText(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

export function sizeText(n: number): string {
  return n >= 1024 * 1024 ? `${(n / 1024 / 1024).toFixed(1)} MB` : `${Math.max(1, Math.round(n / 1024))} KB`;
}
