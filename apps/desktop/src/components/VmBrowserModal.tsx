import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  ArrowLeft,
  ArrowRight,
  Globe,
  Plus,
  RefreshCw,
  ShieldCheck,
  X,
} from "lucide-react";

interface VmBrowserModalProps {
  profileId: string;
  profileName: string;
  exitIp: string | null;
  fingerprintTimezone?: string;
  initialViewportWidth?: number;
  initialViewportHeight?: number;
  vmRunning: boolean;
  onClose: () => void;
  onStartVm: () => Promise<void>;
  onNotify: (msg: string, isError?: boolean) => void;
}

interface CdpTargetTab {
  id: string;
  title: string;
  url: string;
  type: string;
}

interface FramePayload {
  profile_id: string;
  data_base64: string;
  width: number;
  height: number;
}

interface MetaPayload {
  profile_id: string;
  url: string;
  connected: boolean;
  error: string | null;
}

export function VmBrowserModal({
  profileId,
  profileName,
  exitIp,
  fingerprintTimezone,
  initialViewportWidth = 1440,
  initialViewportHeight = 900,
  vmRunning,
  onClose,
  onStartVm,
  onNotify,
}: VmBrowserModalProps) {
  const [connected, setConnected] = useState(false);
  const [connecting, setConnecting] = useState(false);
  const [frameSrc, setFrameSrc] = useState<string | null>(null);
  const [urlInput, setUrlInput] = useState("https://claude.ai");
  const [tabs, setTabs] = useState<CdpTargetTab[]>([]);
  const [activeTabId, setActiveTabId] = useState<string | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const imgRef = useRef<HTMLImageElement | null>(null);
  const viewportSizeRef = useRef<{ w: number; h: number }>({
    w: initialViewportWidth,
    h: initialViewportHeight,
  });

  const refreshTabs = useCallback(async () => {
    try {
      const list = await invoke<CdpTargetTab[]>("vm_browser_list_tabs", {
        profileId,
      });
      setTabs(list);
    } catch {
      // Ignore while connecting
    }
  }, [profileId]);

  const connectBrowser = useCallback(
    async (targetId?: string, initialUrl?: string) => {
      setConnecting(true);
      setErrorMsg(null);
      try {
        const tab = await invoke<CdpTargetTab>("vm_browser_connect", {
          profileId,
          targetId: targetId ?? null,
          initialUrl: initialUrl ?? "https://claude.ai",
        });
        setActiveTabId(tab.id);
        if (tab.url && tab.url !== "about:blank") {
          setUrlInput(tab.url);
        }
        setConnected(true);
        await refreshTabs();
      } catch (err) {
        const msg = String(err);
        setErrorMsg(msg);
        setConnected(false);
      } finally {
        setConnecting(false);
      }
    },
    [profileId, refreshTabs],
  );

  useEffect(() => {
    let unlistenFrame: (() => void) | null = null;
    let unlistenMeta: (() => void) | null = null;

    listen<FramePayload>("vm-browser-frame", (ev) => {
      if (ev.payload.profile_id === profileId) {
        if (ev.payload.width > 0 && ev.payload.height > 0) {
          viewportSizeRef.current = {
            w: ev.payload.width,
            h: ev.payload.height,
          };
        }
        setFrameSrc(`data:image/jpeg;base64,${ev.payload.data_base64}`);
      }
    }).then((fn) => {
      unlistenFrame = fn;
    });

    listen<MetaPayload>("vm-browser-meta", (ev) => {
      if (ev.payload.profile_id === profileId) {
        setConnected(ev.payload.connected);
        if (ev.payload.url) {
          setUrlInput(ev.payload.url);
        }
        if (ev.payload.error) {
          setErrorMsg(ev.payload.error);
        }
      }
    }).then((fn) => {
      unlistenMeta = fn;
    });

    if (vmRunning) {
      connectBrowser();
    }

    return () => {
      unlistenFrame?.();
      unlistenMeta?.();
      invoke("vm_browser_disconnect", { profileId }).catch(() => {});
    };
  }, [profileId, vmRunning, connectBrowser]);

  const mapCoords = (e: React.MouseEvent): { x: number; y: number } => {
    const rect = imgRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= 0 || rect.height <= 0) {
      return { x: 0, y: 0 };
    }
    const { w, h } = viewportSizeRef.current;
    const x = Math.round(((e.clientX - rect.left) / rect.width) * w);
    const y = Math.round(((e.clientY - rect.top) / rect.height) * h);
    return {
      x: Math.max(0, Math.min(w, x)),
      y: Math.max(0, Math.min(h, y)),
    };
  };

  const mapButton = (btn: number): string => {
    if (btn === 2) return "right";
    if (btn === 1) return "middle";
    return "left";
  };

  const sendMouse = (
    kind: string,
    e: React.MouseEvent,
    extra?: { delta_x?: number; delta_y?: number },
  ) => {
    if (!connected) return;
    const { x, y } = mapCoords(e);
    invoke("vm_browser_mouse", {
      profileId,
      event: {
        kind,
        x,
        y,
        button: mapButton(e.button),
        click_count: e.detail || 1,
        delta_x: extra?.delta_x ?? null,
        delta_y: extra?.delta_y ?? null,
      },
    }).catch(() => {});
  };

  const handleWheel = (e: React.WheelEvent) => {
    if (!connected) return;
    e.preventDefault();
    const { x, y } = mapCoords(e);
    invoke("vm_browser_mouse", {
      profileId,
      event: {
        kind: "mouseWheel",
        x,
        y,
        button: "none",
        click_count: 0,
        delta_x: e.deltaX,
        delta_y: e.deltaY,
      },
    }).catch(() => {});
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (!connected) return;
    e.preventDefault();
    const modifiers =
      (e.altKey ? 1 : 0) |
      (e.ctrlKey ? 2 : 0) |
      (e.metaKey ? 4 : 0) |
      (e.shiftKey ? 8 : 0);

    if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
      invoke("vm_browser_key", {
        profileId,
        event: {
          kind: "insertText",
          text: e.key,
        },
      }).catch(() => {});
      return;
    }

    invoke("vm_browser_key", {
      profileId,
      event: {
        kind: "rawKeyDown",
        key: e.key,
        code: e.code,
        windows_virtual_key_code: e.keyCode || null,
        modifiers,
      },
    }).catch(() => {});
  };

  const handleKeyUp = (e: React.KeyboardEvent) => {
    if (!connected) return;
    invoke("vm_browser_key", {
      profileId,
      event: {
        kind: "keyUp",
        key: e.key,
        code: e.code,
        windows_virtual_key_code: e.keyCode || null,
      },
    }).catch(() => {});
  };

  const handleNavigate = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!urlInput.trim()) return;
    try {
      await invoke("vm_browser_navigate", { profileId, url: urlInput.trim() });
      viewportRef.current?.focus();
    } catch (err) {
      onNotify(`跳转失败: ${String(err)}`, true);
    }
  };

  const handleNewTab = async () => {
    try {
      const tab = await invoke<CdpTargetTab>("vm_browser_new_tab", {
        profileId,
        url: "https://claude.ai",
      });
      setActiveTabId(tab.id);
      await refreshTabs();
    } catch (err) {
      onNotify(String(err), true);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 backdrop-blur-xs p-5">
      <div className="w-full max-w-[1260px] h-full max-h-[860px] flex flex-col rounded-xl bg-[#0e1118] border border-white/15 shadow-2xl overflow-hidden">
        {/* Browser Window Header & Tabs */}
        <div className="flex items-center justify-between px-3.5 py-2 bg-[#141824] border-b border-white/[0.08]">
          <div className="flex items-center gap-2 min-w-0">
            <Globe className="w-4 h-4 text-cyan-400 shrink-0" />
            <span className="text-xs font-semibold text-white shrink-0">
              VM 内置 Chromium — {profileName}
            </span>
            <span className="inline-flex items-center gap-1 rounded-full bg-emerald-500/15 border border-emerald-500/30 px-2 py-0.5 text-[10px] font-mono text-emerald-300 shrink-0">
              <ShieldCheck className="w-3 h-3" />
              静态住宅 IP 锁死 {exitIp ? `(${exitIp})` : ""}
            </span>
            {fingerprintTimezone && (
              <span className="inline-flex items-center rounded-full bg-indigo-500/15 border border-indigo-400/30 px-2 py-0.5 text-[10px] font-mono text-indigo-200 shrink-0">
                {fingerprintTimezone} · {viewportSizeRef.current.w}×{viewportSizeRef.current.h}
              </span>
            )}

            {/* Tabs */}
            <div className="flex items-center gap-1 ml-2 overflow-x-auto">
              {tabs.map((t) => (
                <button
                  key={t.id}
                  onClick={() => connectBrowser(t.id)}
                  className={`max-w-[160px] truncate rounded px-2 py-0.5 text-[11px] cursor-pointer transition ${
                    activeTabId === t.id
                      ? "bg-indigo-500/25 text-white border border-indigo-400/40"
                      : "bg-white/[0.05] text-zinc-400 hover:text-zinc-200"
                  }`}
                  title={t.url}
                >
                  {t.title || t.url || "New Tab"}
                </button>
              ))}
              {connected && (
                <button
                  onClick={handleNewTab}
                  title="新建标签页"
                  className="p-1 rounded bg-white/[0.05] hover:bg-white/[0.12] text-zinc-300 cursor-pointer"
                >
                  <Plus className="w-3 h-3" />
                </button>
              )}
            </div>
          </div>

          <button
            onClick={onClose}
            className="p-1 text-zinc-400 hover:text-white cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        {/* Navigation Bar */}
        <form
          onSubmit={handleNavigate}
          className="flex items-center gap-2 px-3 py-2 bg-[#10131b] border-b border-white/[0.07]"
        >
          <button
            type="button"
            onClick={() =>
              invoke("vm_browser_history", { profileId, delta: -1 }).catch(
                () => {},
              )
            }
            className="p-1.5 rounded bg-white/[0.05] hover:bg-white/[0.1] text-zinc-300 cursor-pointer"
          >
            <ArrowLeft className="w-3.5 h-3.5" />
          </button>
          <button
            type="button"
            onClick={() =>
              invoke("vm_browser_history", { profileId, delta: 1 }).catch(
                () => {},
              )
            }
            className="p-1.5 rounded bg-white/[0.05] hover:bg-white/[0.1] text-zinc-300 cursor-pointer"
          >
            <ArrowRight className="w-3.5 h-3.5" />
          </button>
          <button
            type="button"
            onClick={() =>
              invoke("vm_browser_reload", { profileId }).catch(() => {})
            }
            className="p-1.5 rounded bg-white/[0.05] hover:bg-white/[0.1] text-zinc-300 cursor-pointer"
          >
            <RefreshCw className="w-3.5 h-3.5" />
          </button>

          <input
            value={urlInput}
            onChange={(e) => setUrlInput(e.target.value)}
            placeholder="https://claude.ai 或 https://ipwho.is"
            className="flex-1 rounded-md bg-[#090b10] border border-white/10 px-3 py-1 text-xs font-mono text-zinc-100 focus:outline-none focus:border-indigo-400"
          />

          <button
            type="submit"
            className="rounded-md bg-indigo-500 hover:bg-indigo-400 text-white px-3 py-1 text-xs font-medium cursor-pointer"
          >
            访问
          </button>

          <button
            type="button"
            onClick={() => {
              setUrlInput("https://ipwho.is");
              invoke("vm_browser_navigate", {
                profileId,
                url: "https://ipwho.is",
              }).catch(() => {});
            }}
            className="rounded-md bg-white/[0.06] hover:bg-white/[0.12] text-zinc-200 px-2.5 py-1 text-xs cursor-pointer"
          >
            查出口 IP
          </button>

          <button
            type="button"
            onClick={() => connectBrowser()}
            disabled={connecting}
            className="rounded-md bg-emerald-500/20 hover:bg-emerald-500/30 text-emerald-300 border border-emerald-500/30 px-2.5 py-1 text-xs cursor-pointer"
          >
            {connecting ? "连接中..." : "重连 CDP"}
          </button>
        </form>

        {/* Interactive CDP Screencast Canvas */}
        <div
          ref={viewportRef}
          tabIndex={0}
          onKeyDown={handleKeyDown}
          onKeyUp={handleKeyUp}
          onPaste={(e) => {
            if (!connected) return;
            const txt = e.clipboardData.getData("text");
            if (txt) {
              invoke("vm_browser_key", {
                profileId,
                event: { kind: "insertText", text: txt },
              }).catch(() => {});
            }
          }}
          className="flex-1 min-h-0 flex items-center justify-center bg-[#06080c] overflow-hidden outline-none relative"
        >
          {frameSrc ? (
            <img
              ref={imgRef}
              src={frameSrc}
              alt="VM Chromium Live Viewport"
              draggable={false}
              onMouseDown={(e) => {
                viewportRef.current?.focus();
                sendMouse("mousePressed", e);
              }}
              onMouseUp={(e) => sendMouse("mouseReleased", e)}
              onMouseMove={(e) => {
                if (e.buttons > 0) sendMouse("mouseMoved", e);
              }}
              onWheel={handleWheel}
              onContextMenu={(e) => e.preventDefault()}
              className="max-w-full max-h-full object-contain cursor-default shadow-2xl border border-white/[0.06]"
            />
          ) : (
            <div className="max-w-md text-center space-y-3 p-6">
              <div className="text-sm font-medium text-zinc-200">
                {connecting
                  ? "正在通过零泄露网关连接 VM 内置 Chromium (CDP 9222)..."
                  : vmRunning
                    ? "等待 VM 内置 Chromium 启动画面..."
                    : "当前 Profile 的隔离虚拟机尚未启动"}
              </div>
              {errorMsg && (
                <div className="rounded-lg bg-rose-950/60 border border-rose-500/30 p-3 text-xs font-mono text-rose-200 break-all">
                  {errorMsg}
                </div>
              )}
              <div className="flex items-center justify-center gap-2 pt-1">
                {!vmRunning && (
                  <button
                    onClick={async () => {
                      await onStartVm();
                      setTimeout(() => connectBrowser(), 4000);
                    }}
                    className="rounded-md bg-emerald-600 hover:bg-emerald-500 text-white px-4 py-1.5 text-xs font-medium cursor-pointer"
                  >
                    立即启动隔离 VM
                  </button>
                )}
                <button
                  onClick={() => connectBrowser()}
                  className="rounded-md bg-indigo-500 hover:bg-indigo-400 text-white px-4 py-1.5 text-xs font-medium cursor-pointer"
                >
                  连接 Chromium 画面
                </button>
              </div>
              <p className="text-[11px] text-zinc-500">
                提示：此画面直接由 VM 内部原生 Chromium 渲染，与 Playwright / Chrome DevTools MCP 共享登录态与静态住宅 IP。
              </p>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
