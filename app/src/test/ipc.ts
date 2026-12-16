import { mockIPC } from "@tauri-apps/api/mocks";

export interface Recorded { cmd: string; args: Record<string, unknown> | undefined }

/** Installs mockIPC (with event mocking) and records every command call. */
export function installIpc(handler: (cmd: string, args: Record<string, unknown> | undefined) => unknown) {
  const calls: Recorded[] = [];
  mockIPC(
    (cmd, args) => {
      const a = args as Record<string, unknown> | undefined;
      calls.push({ cmd, args: a });
      return handler(cmd, a);
    },
    { shouldMockEvents: true },
  );
  return {
    calls,
    count: (cmd: string) => calls.filter((c) => c.cmd === cmd).length,
    last: (cmd: string) => [...calls].reverse().find((c) => c.cmd === cmd),
  };
}
