import { invoke } from "@tauri-apps/api/core";
import type { TerminalTarget } from "./terminalAppearance";

// Coalesce native resize events and serialize guest requests so the final size wins.
export function terminalResize(profileId: string, target: () => TerminalTarget,
  dimensions: () => { cols: number; rows: number }, onError: (message: string) => void) {
  let timer: ReturnType<typeof setTimeout>;
  let active = true;
  let busy = false;
  let pending = false;
  async function flush() {
    if (!active || busy || !pending) return;
    busy = true;
    pending = false;
    const { cols, rows } = dimensions();
    try {
      if (cols > 0 && rows > 0) {
        if (target() === "vm") await invoke("vm_console_resize", { profileId, cols, rows });
        else await invoke("pty_resize", { sessionId: `term-${profileId}`, cols, rows });
      }
    } catch (err) {
      if (active) onError(String(err));
    } finally {
      busy = false;
      if (pending) void flush();
    }
  }
  return {
    schedule() { pending = true; clearTimeout(timer); timer = setTimeout(flush, 120); },
    dispose() { active = false; clearTimeout(timer); },
  };
}
