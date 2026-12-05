import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect } from "react";
import { type CdpTargetTab, type ContextMenuState } from "./browserModels";

interface Props {
  profileId: string;
  onClose: () => void;
  onNotify: (msg: string, isError?: boolean) => void;
  connected: boolean;
  setUrlInput: React.Dispatch<React.SetStateAction<string>>;
  tabs: CdpTargetTab[];
  zoomPct: number;
  setZoomPct: React.Dispatch<React.SetStateAction<number>>;
  setContextMenu: React.Dispatch<React.SetStateAction<ContextMenuState | null>>;
  imgRef: React.RefObject<HTMLImageElement | null>;
  omniboxRef: React.RefObject<HTMLInputElement | null>;
  isComposingRef: React.RefObject<boolean>;
  activeTabIdRef: React.RefObject<string | null>;
  connectedRef: React.RefObject<boolean>;
  viewportSizeRef: React.RefObject<{ w: number; h: number; }>;
  refreshTabs: () => Promise<void>;
  focusViewportInput: () => void;
  connectBrowser: (targetId?: string, urlOverride?: string, openNewTab?: boolean, reuseBlank?: boolean) => Promise<void>;
}

export function useBrowserInputs({ profileId, onClose, onNotify, connected, setUrlInput, tabs, zoomPct, setZoomPct, setContextMenu,
  imgRef, omniboxRef, isComposingRef, activeTabIdRef, connectedRef, viewportSizeRef, refreshTabs,
  focusViewportInput, connectBrowser, }: Props) {
  const navigateTo = useCallback(
    async (raw: string) => {
      const trimmed = raw.trim();
      if (!trimmed) return;
      setContextMenu(null);
      setUrlInput(trimmed);
      try {
        await invoke("vm_browser_navigate", { profileId, url: trimmed });
        focusViewportInput();
      } catch (err) {
        onNotify(`跳转失败: ${String(err)}`, true);
      }
    },
    [profileId, focusViewportInput, onNotify],
  );

  const handleNewTab = useCallback(
    async (url = "https://www.google.com") => {
      setContextMenu(null);
      await connectBrowser(undefined, url, true, false);
    },
    [connectBrowser],
  );

  const handleCloseTab = useCallback(
    async (targetId: string) => {
      setContextMenu(null);
      const remaining = tabs.filter((t) => t.id !== targetId);
      try {
        await invoke("vm_browser_close_tab", { profileId, targetId });
      } catch (err) {
        onNotify(String(err), true);
        return;
      }
      if (remaining.length === 0) {
        onClose();
        return;
      }
      if (activeTabIdRef.current === targetId) {
        const idx = tabs.findIndex((t) => t.id === targetId);
        const fallback = remaining[Math.min(idx, remaining.length - 1)];
        if (fallback) {
          await connectBrowser(fallback.id);
          return;
        }
      }
      await refreshTabs();
    },
    [tabs, profileId, onClose, onNotify, connectBrowser, refreshTabs],
  );

  const applyZoom = useCallback(
    async (nextPct: number) => {
      const clamped = Math.max(50, Math.min(200, nextPct));
      setZoomPct(clamped);
      try {
        await invoke("vm_browser_eval", {
          profileId,
          expression: `document.documentElement.style.zoom = "${clamped}%"`,
        });
      } catch {
        // Ignore
      }
    },
    [profileId],
  );

  const handleCopySelection = useCallback(async () => {
    try {
      const selected = await invoke<string | null>("vm_browser_eval", {
        profileId,
        expression: `(() => {
          const el = document.activeElement;
          if (el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA') && typeof el.selectionStart === 'number') {
            return el.value.slice(el.selectionStart, el.selectionEnd);
          }
          return window.getSelection ? window.getSelection().toString() : '';
        })()`,
      });
      if (selected) {
        await navigator.clipboard.writeText(selected);
        onNotify("已复制选中文本");
      }
    } catch {
      // Ignore
    }
  }, [profileId, onNotify]);

  const handlePasteFromClipboard = useCallback(async () => {
    try {
      const txt = await navigator.clipboard.readText();
      if (txt) {
        await invoke("vm_browser_key", {
          profileId,
          event: { kind: "insertText", text: txt },
        });
      }
    } catch (err) {
      onNotify(`无法读取剪贴板：${String(err)}`, true);
    }
  }, [profileId, onNotify]);

  const sendCtrlCombo = useCallback(
    (key: string, code: string, vk: number, shift = false) => {
      const modifiers = 2 | (shift ? 8 : 0); // Ctrl (+ optional Shift) for Linux Chromium
      invoke("vm_browser_key", {
        profileId,
        event: {
          kind: "rawKeyDown",
          key,
          code,
          windows_virtual_key_code: vk,
          modifiers,
        },
      }).catch(() => { });
      invoke("vm_browser_key", {
        profileId,
        event: {
          kind: "keyUp",
          key,
          code,
          windows_virtual_key_code: vk,
          modifiers,
        },
      }).catch(() => { });
    },
    [profileId],
  );

  // Global macOS Chrome keyboard shortcuts while modal is open
  useEffect(() => {
    const onGlobalKeyDown = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey)) return;
      const k = e.key.toLowerCase();
      if (k === "l") {
        e.preventDefault();
        omniboxRef.current?.focus();
        omniboxRef.current?.select();
        return;
      }
      if (k === "t") {
        e.preventDefault();
        if (connectedRef.current) handleNewTab();
        return;
      }
      if (k === "w") {
        e.preventDefault();
        if (activeTabIdRef.current && connectedRef.current) {
          handleCloseTab(activeTabIdRef.current);
        } else {
          onClose();
        }
        return;
      }
      if (k === "r") {
        e.preventDefault();
        if (connectedRef.current) {
          invoke("vm_browser_reload", { profileId }).catch(() => { });
        }
        return;
      }
      if (e.key === "[") {
        e.preventDefault();
        if (connectedRef.current) {
          invoke("vm_browser_history", { profileId, delta: -1 }).catch(
            () => { },
          );
        }
        return;
      }
      if (e.key === "]") {
        e.preventDefault();
        if (connectedRef.current) {
          invoke("vm_browser_history", { profileId, delta: 1 }).catch(() => { });
        }
        return;
      }
      if (e.key === "=" || e.key === "+") {
        e.preventDefault();
        applyZoom(zoomPct + 10);
        return;
      }
      if (e.key === "-") {
        e.preventDefault();
        applyZoom(zoomPct - 10);
        return;
      }
      if (e.key === "0") {
        e.preventDefault();
        applyZoom(100);
      }
    };
    window.addEventListener("keydown", onGlobalKeyDown);
    return () => window.removeEventListener("keydown", onGlobalKeyDown);
  }, [profileId, zoomPct, handleNewTab, handleCloseTab, applyZoom, onClose]);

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
        button: kind === "mouseMoved" && e.buttons === 0 ? "none" : mapButton(e.button),
        click_count: kind === "mouseMoved" ? 0 : e.detail || 1,
        delta_x: extra?.delta_x ?? null,
        delta_y: extra?.delta_y ?? null,
      },
    }).catch(() => { });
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
    }).catch(() => { });
  };

  const handleContextMenu = async (e: React.MouseEvent) => {
    e.preventDefault();
    if (!connected) return;
    const { x, y } = mapCoords(e);
    const menuX = Math.min(e.clientX, window.innerWidth - 210);
    const menuY = Math.min(e.clientY, window.innerHeight - 280);

    let linkUrl: string | null = null;
    let selectedText = "";
    try {
      const raw = await invoke<string | null>("vm_browser_eval", {
        profileId,
        expression: `(() => {
          const el = document.elementFromPoint(${x}, ${y});
          const a = el ? el.closest('a[href]') : null;
          const sel = window.getSelection ? window.getSelection().toString() : '';
          return JSON.stringify({ href: a ? a.href : null, sel });
        })()`,
      });
      if (raw) {
        const parsed = JSON.parse(raw) as { href?: string | null; sel?: string };
        linkUrl = parsed.href || null;
        selectedText = parsed.sel || "";
      }
    } catch {
      // Fall back to standard menu
    }
    setContextMenu({
      clientX: menuX,
      clientY: menuY,
      linkUrl,
      selectedText,
    });
  };

  const handleViewportKeyDown = (e: React.KeyboardEvent) => {
    if (!connected || isComposingRef.current || e.nativeEvent.isComposing) {
      return;
    }

    if (!e.altKey && e.key.toLowerCase() === "v") {
      if (e.metaKey) return; // Native macOS paste event carries the clipboard text.
      if (e.ctrlKey) {
        e.preventDefault();
        void handlePasteFromClipboard();
        return;
      }
    }
    if (e.nativeEvent.keyCode === 229) return;

    // Translate macOS Cmd editing shortcuts cleanly into Linux Chromium + host clipboard
    if (e.metaKey && !e.ctrlKey && !e.altKey) {
      const k = e.key.toLowerCase();
      if (k === "c") {
        e.preventDefault();
        handleCopySelection();
        return;
      }
      if (k === "x") {
        e.preventDefault();
        handleCopySelection().then(() => sendCtrlCombo("x", "KeyX", 88));
        return;
      }
      if (k === "a") {
        e.preventDefault();
        sendCtrlCombo("a", "KeyA", 65);
        return;
      }
      if (k === "z") {
        e.preventDefault();
        sendCtrlCombo("z", "KeyZ", 90, e.shiftKey);
        return;
      }
      return;
    }

    if (e.key === "Process" || e.key === "Dead") return;

    if (e.key.length === 1 && !e.ctrlKey && !e.metaKey) return; // Let native input and IME commit text.
    e.preventDefault();
    const modifiers =
      (e.altKey ? 1 : 0) |
      (e.ctrlKey ? 2 : 0) |
      (e.metaKey ? 4 : 0) |
      (e.shiftKey ? 8 : 0);

    invoke("vm_browser_key", {
      profileId,
      event: {
        kind: e.key === "Enter" ? "keyDown" : "rawKeyDown",
        text: e.key === "Enter" ? "\r" : undefined,
        key: e.key,
        code: e.code,
        windows_virtual_key_code: e.keyCode || null,
        modifiers,
      },
    }).catch(() => { });
  };

  const handleViewportKeyUp = (e: React.KeyboardEvent) => {
    if (!connected || isComposingRef.current || e.nativeEvent.isComposing) {
      return;
    }
    if (e.metaKey || e.nativeEvent.keyCode === 229 || (e.key.length === 1 && !e.ctrlKey)) return;
    invoke("vm_browser_key", {
      profileId,
      event: {
        kind: "keyUp",
        key: e.key,
        code: e.code,
        windows_virtual_key_code: e.keyCode || null,
      },
    }).catch(() => { });
  };

  return {
    navigateTo, handleNewTab, handleCloseTab, applyZoom, handlePasteFromClipboard, sendCtrlCombo,
    sendMouse, handleWheel, handleContextMenu, handleViewportKeyDown, handleViewportKeyUp,
  };
}
