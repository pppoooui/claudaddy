import { WebviewWindow } from "@tauri-apps/api/webviewWindow";

export interface WorkspaceWindowOptions {
  profileId: string;
  profileName: string;
  dir?: string | null;
  sessionId?: string | null;
  sessionTitle?: string | null;
  model?: string;
  permission?: string;
}

/**
 * Open (or focus) the independent official-style Claude Code workspace window.
 * The window has its own chat state and a separate login/account footer; it is
 * not a mirror of the main window.
 */
export async function openWorkspaceWindow(options: WorkspaceWindowOptions): Promise<void> {
  const label = `workspace-${options.profileId}`;
  const existing = await WebviewWindow.getByLabel(label);
  if (existing) {
    await existing.setFocus();
    return;
  }
  const params = new URLSearchParams({
    view: "workspace",
    profile: options.profileId,
    dir: options.dir ?? "",
    session: options.sessionId ?? "",
    title: options.sessionTitle ?? "",
    model: options.model ?? "auto",
    permission: options.permission ?? "auto",
  });
  const win = new WebviewWindow(label, {
    url: `index.html?${params}`,
    title: `${options.profileName} · Claude Code`,
    width: 1360,
    height: 900,
    minWidth: 980,
    minHeight: 640,
    theme: "light",
    titleBarStyle: "overlay",
    hiddenTitle: true,
    backgroundColor: "#F7F7F6",
    center: true,
    resizable: true,
    maximizable: true,
  });
  await new Promise<void>((resolve, reject) => {
    void win.once("tauri://created", () => resolve()).catch(reject);
    void win.once("tauri://error", (event) => reject(event.payload)).catch(reject);
  });
}
