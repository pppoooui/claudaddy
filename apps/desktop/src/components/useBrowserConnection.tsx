import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect } from "react";
import { type BookmarkItem, type CdpTargetTab, type ContextMenuState, type FramePayload, loadSavedBookmarks, type MetaPayload } from "./browserModels";

interface Props {
  profileId: string;
  initialViewportWidth: number;
  initialViewportHeight: number;
  initialUrl: string | null;
  vmRunning: boolean;
  connected: boolean;
  setConnected: React.Dispatch<React.SetStateAction<boolean>>;
  setConnecting: React.Dispatch<React.SetStateAction<boolean>>;
  setIsLoading: React.Dispatch<React.SetStateAction<boolean>>;
  setFrameSrc: React.Dispatch<React.SetStateAction<string | null>>;
  setCurrentUrl: React.Dispatch<React.SetStateAction<string>>;
  setUrlInput: React.Dispatch<React.SetStateAction<string>>;
  setTabs: React.Dispatch<React.SetStateAction<CdpTargetTab[]>>;
  setActiveTabId: React.Dispatch<React.SetStateAction<string | null>>;
  setErrorMsg: React.Dispatch<React.SetStateAction<string | null>>;
  maximized: boolean;
  showBookmarksBar: boolean;
  setBookmarks: React.Dispatch<React.SetStateAction<BookmarkItem[]>>;
  setZoomPct: React.Dispatch<React.SetStateAction<number>>;
  contextMenu: ContextMenuState | null;
  setContextMenu: React.Dispatch<React.SetStateAction<ContextMenuState | null>>;
  viewportRef: React.RefObject<HTMLDivElement | null>;
  imeInputRef: React.RefObject<HTMLInputElement | null>;
  activeTabIdRef: React.RefObject<string | null>;
  omniboxFocusedRef: React.RefObject<boolean>;
  viewportSizeRef: React.RefObject<{ w: number; h: number; }>;
  lastSentResizeRef: React.RefObject<{ w: number; h: number; }>;
  openedInitialOauthUrlRef: React.RefObject<string | null>;
}

export function useBrowserConnection({ profileId, initialViewportWidth, initialViewportHeight, initialUrl, vmRunning, connected,
  setConnected, setConnecting, setIsLoading, setFrameSrc, setCurrentUrl, setUrlInput, setTabs,
  setActiveTabId, setErrorMsg, maximized, showBookmarksBar, setBookmarks, setZoomPct, contextMenu,
  setContextMenu, viewportRef, imeInputRef, activeTabIdRef, omniboxFocusedRef, viewportSizeRef,
  lastSentResizeRef, openedInitialOauthUrlRef, }: Props) {
  useEffect(() => {
    setBookmarks(loadSavedBookmarks(profileId));
  }, [profileId]);

  const persistBookmarks = useCallback(
    (next: BookmarkItem[]) => {
      setBookmarks(next);
      try {
        localStorage.setItem(
          `claudaddy_bookmarks_${profileId}`,
          JSON.stringify(next),
        );
      } catch {
        // Ignore storage quota errors
      }
    },
    [profileId],
  );

  const measureViewport = useCallback((): {
    w: number;
    h: number;
    dpr: number;
  } => {
    const el = viewportRef.current;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    if (!el) {
      return { w: initialViewportWidth, h: initialViewportHeight, dpr };
    }
    const rect = el.getBoundingClientRect();
    const w = Math.max(640, Math.min(2560, Math.round(rect.width)));
    const h = Math.max(420, Math.min(1600, Math.round(rect.height)));
    return { w, h, dpr };
  }, [initialViewportWidth, initialViewportHeight]);

  const refreshTabs = useCallback(async () => {
    try {
      const list = await invoke<CdpTargetTab[]>("vm_browser_list_tabs", {
        profileId,
      });
      setTabs(list);
      const cur = list.find((t) => t.id === activeTabIdRef.current);
      if (cur && cur.url && cur.url !== "about:blank") {
        setCurrentUrl(cur.url);
        if (!omniboxFocusedRef.current) {
          setUrlInput(cur.url);
        }
      }
    } catch {
      // Ignore transient errors while connecting
    }
  }, [profileId]);

  const focusViewportInput = useCallback(() => {
    imeInputRef.current?.focus({ preventScroll: true });
  }, []);

  const connectBrowser = useCallback(
    async (
      targetId?: string,
      urlOverride?: string,
      openNewTab = false,
      reuseBlank = false,
    ) => {
      setConnecting(true);
      setErrorMsg(null);
      setContextMenu(null);
      const { w, h, dpr } = measureViewport();
      lastSentResizeRef.current = { w, h };
      try {
        const tab =
          openNewTab && urlOverride
            ? await invoke<CdpTargetTab>("vm_browser_new_tab", {
              profileId,
              url: urlOverride,
              viewportWidth: w,
              viewportHeight: h,
              deviceScaleFactor: dpr,
              reuseBlank,
            })
            : await invoke<CdpTargetTab>("vm_browser_connect", {
              profileId,
              targetId: targetId ?? null,
              initialUrl: urlOverride ?? "https://claude.ai",
              viewportWidth: w,
              viewportHeight: h,
              deviceScaleFactor: dpr,
            });
        setActiveTabId(tab.id);
        setZoomPct(100);
        const displayUrl =
          urlOverride || (tab.url && tab.url !== "about:blank" ? tab.url : "");
        if (displayUrl) {
          setCurrentUrl(displayUrl);
          setUrlInput(displayUrl);
        }
        setConnected(true);
        await refreshTabs();
        setTimeout(() => refreshTabs(), 1200);
        setTimeout(() => focusViewportInput(), 60);
      } catch (err) {
        const msg = String(err);
        setErrorMsg(msg);
        setConnected(false);
      } finally {
        setConnecting(false);
      }
    },
    [profileId, measureViewport, refreshTabs, focusViewportInput],
  );

  // Subscribe to CDP screencast frames & Chrome navigation/tab/loading metadata
  useEffect(() => {
    let disposed = false;
    let unlistenFrame: (() => void) | null = null;
    let unlistenMeta: (() => void) | null = null;

    listen<FramePayload>("vm-browser-frame", (ev) => {
      if (disposed) return;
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
      if (disposed) fn();
      else unlistenFrame = fn;
    });

    listen<MetaPayload>("vm-browser-meta", (ev) => {
      if (disposed) return;
      if (ev.payload.profile_id !== profileId) return;
      setConnected(ev.payload.connected);
      if (typeof ev.payload.loading === "boolean") {
        setIsLoading(ev.payload.loading);
      }
      if (ev.payload.url && ev.payload.url !== "about:blank") {
        setCurrentUrl(ev.payload.url);
        if (!omniboxFocusedRef.current) {
          setUrlInput(ev.payload.url);
        }
      }
      if (ev.payload.error) {
        setErrorMsg(ev.payload.error);
      }
      if (ev.payload.new_target_id) {
        const newId = ev.payload.new_target_id;
        refreshTabs();
        connectBrowser(newId);
      } else if (ev.payload.tabs_changed) {
        refreshTabs();
      }
    }).then((fn) => {
      if (disposed) fn();
      else unlistenMeta = fn;
    });

    if (vmRunning) {
      connectBrowser(
        undefined,
        initialUrl || "https://claude.ai",
        Boolean(initialUrl),
        true,
      );
      if (initialUrl) {
        openedInitialOauthUrlRef.current = initialUrl;
      }
    }

    return () => {
      disposed = true;
      unlistenFrame?.();
      unlistenMeta?.();
      invoke("vm_browser_disconnect", { profileId }).catch(() => { });
    };
  }, [profileId, vmRunning, connectBrowser, refreshTabs]);

  // Periodically keep tab titles & URLs fresh (catches SPA document.title updates)
  useEffect(() => {
    if (!connected) return;
    const timer = setInterval(() => {
      refreshTabs();
    }, 3000);
    return () => clearInterval(timer);
  }, [connected, refreshTabs]);

  // Dynamically resize Chromium viewport to match Chrome modal container edge-to-edge
  useEffect(() => {
    const el = viewportRef.current;
    if (!el || !connected) return;

    let timer: ReturnType<typeof setTimeout> | null = null;
    const scheduleResize = () => {
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => {
        const { w, h, dpr } = measureViewport();
        if (
          Math.abs(w - lastSentResizeRef.current.w) >= 6 ||
          Math.abs(h - lastSentResizeRef.current.h) >= 6
        ) {
          lastSentResizeRef.current = { w, h };
          invoke("vm_browser_resize", {
            profileId,
            width: w,
            height: h,
            deviceScaleFactor: dpr,
          }).catch(() => { });
        }
      }, 150);
    };

    scheduleResize();
    const ro = new ResizeObserver(scheduleResize);
    ro.observe(el);
    return () => {
      if (timer) clearTimeout(timer);
      ro.disconnect();
    };
  }, [connected, maximized, showBookmarksBar, profileId, measureViewport]);

  // When an OAuth authorization URL arrives while the modal is already open, navigate directly to it
  useEffect(() => {
    if (
      initialUrl &&
      connected &&
      openedInitialOauthUrlRef.current !== initialUrl
    ) {
      openedInitialOauthUrlRef.current = initialUrl;
      setCurrentUrl(initialUrl);
      setUrlInput(initialUrl);
      invoke("vm_browser_navigate", { profileId, url: initialUrl }).catch(
        () => { },
      );
    }
  }, [initialUrl, connected, profileId]);

  // Close context menu on outside click
  useEffect(() => {
    if (!contextMenu) return;
    const onDocDown = () => setContextMenu(null);
    window.addEventListener("mousedown", onDocDown);
    return () => window.removeEventListener("mousedown", onDocDown);
  }, [contextMenu]);

  return { persistBookmarks, refreshTabs, focusViewportInput, connectBrowser, };
}
