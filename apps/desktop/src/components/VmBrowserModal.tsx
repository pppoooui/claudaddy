import { useEffect, useMemo, useRef, useState } from "react";
import { BrowserToolbar } from "./BrowserToolbar";
import { BrowserViewport } from "./BrowserViewport";
import { type BookmarkItem, type CdpTargetTab, type ContextMenuState, extractHost, formatTabTitle, loadSavedBookmarks, type VmBrowserModalProps } from "./browserModels";
import { useBrowserConnection } from "./useBrowserConnection";
import { useBrowserInputs } from "./useBrowserInputs";

export function VmBrowserModal({
  profileId,
  profileName,
  exitIp,
  fingerprintTimezone,
  initialViewportWidth = 1440,
  initialViewportHeight = 900,
  initialUrl = null,
  oauthMode = false,
  onSubmitAuthCode,
  vmRunning,
  onClose,
  onStartVm,
  onNotify,
}: VmBrowserModalProps) {
  const [connected, setConnected] = useState(false);
  const [connecting, setConnecting] = useState(false);
  const [isLoading, setIsLoading] = useState(false);
  const [frameSrc, setFrameSrc] = useState<string | null>(null);
  const [currentUrl, setCurrentUrl] = useState(initialUrl || "https://claude.ai");
  const [urlInput, setUrlInput] = useState(initialUrl || "https://claude.ai");
  const [omniboxFocused, setOmniboxFocused] = useState(false);
  const [authCodeInput, setAuthCodeInput] = useState("");
  const [submittingCode, setSubmittingCode] = useState(false);
  const [tabs, setTabs] = useState<CdpTargetTab[]>([]);
  const [activeTabId, setActiveTabId] = useState<string | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [maximized, setMaximized] = useState(false);
  const browserSurface = useRef<(HTMLDivElement & { webkitRequestFullscreen?: () => void })>(null);
  const fullscreenDocument = document as Document & {
    webkitFullscreenElement?: Element;
    webkitExitFullscreen?: () => void;
  };
  useEffect(() => {
    const sync = () => {
      setMaximized((document.fullscreenElement ?? fullscreenDocument.webkitFullscreenElement) === browserSurface.current);
      imeInputRef.current?.focus({ preventScroll: true });
    };
    document.addEventListener("fullscreenchange", sync);
    document.addEventListener("webkitfullscreenchange", sync);
    return () => {
      document.removeEventListener("fullscreenchange", sync);
      document.removeEventListener("webkitfullscreenchange", sync);
    };
  }, []);
  const toggleFullscreen = async () => {
    try {
      if (document.fullscreenElement) await document.exitFullscreen();
      else if (fullscreenDocument.webkitFullscreenElement) fullscreenDocument.webkitExitFullscreen?.();
      else if (browserSurface.current?.requestFullscreen) await browserSurface.current.requestFullscreen();
      else if (browserSurface.current?.webkitRequestFullscreen) browserSurface.current.webkitRequestFullscreen();
      else throw new Error("当前 WebView 不支持元素全屏");
    } catch (err) {
      onNotify(`浏览器全屏失败：${String(err)}`, true);
    }
  };
  const [showBookmarksBar, setShowBookmarksBar] = useState(!oauthMode);
  const [bookmarks, setBookmarks] = useState<BookmarkItem[]>(() =>
    loadSavedBookmarks(profileId),
  );
  const [zoomPct, setZoomPct] = useState(100);
  const [contextMenu, setContextMenu] = useState<ContextMenuState | null>(null);

  const viewportRef = useRef<HTMLDivElement | null>(null);
  const imgRef = useRef<HTMLImageElement | null>(null);
  const omniboxRef = useRef<HTMLInputElement | null>(null);
  const imeInputRef = useRef<HTMLInputElement | null>(null);
  const isComposingRef = useRef(false);
  const lastHoverSentRef = useRef(0);
  const activeTabIdRef = useRef<string | null>(null);
  activeTabIdRef.current = activeTabId;
  const connectedRef = useRef(false);
  connectedRef.current = connected;
  const omniboxFocusedRef = useRef(false);
  omniboxFocusedRef.current = omniboxFocused;

  const viewportSizeRef = useRef<{ w: number; h: number }>({
    w: initialViewportWidth,
    h: initialViewportHeight,
  });
  const lastSentResizeRef = useRef<{ w: number; h: number }>({ w: 0, h: 0 });
  const openedInitialOauthUrlRef = useRef<string | null>(null);

  const { persistBookmarks, refreshTabs, focusViewportInput, connectBrowser, } = useBrowserConnection({
    profileId, initialViewportWidth, initialViewportHeight, initialUrl, vmRunning, connected,
    setConnected, setConnecting, setIsLoading, setFrameSrc, setCurrentUrl, setUrlInput, setTabs,
    setActiveTabId, setErrorMsg, maximized, showBookmarksBar, setBookmarks, setZoomPct, contextMenu,
    setContextMenu, viewportRef, imeInputRef, activeTabIdRef, omniboxFocusedRef, viewportSizeRef,
    lastSentResizeRef, openedInitialOauthUrlRef,
  });
  const { navigateTo, handleNewTab, handleCloseTab, applyZoom, handlePasteFromClipboard, sendCtrlCombo,
    sendMouse, handleWheel, handleContextMenu, handleViewportKeyDown, handleViewportKeyUp, } = useBrowserInputs({
      profileId, onClose, onNotify, connected, setUrlInput, tabs, zoomPct, setZoomPct, setContextMenu,
      imgRef, omniboxRef, isComposingRef, activeTabIdRef, connectedRef, viewportSizeRef, refreshTabs,
      focusViewportInput, connectBrowser,
    });
  const activeTab = useMemo(
    () => tabs.find((t) => t.id === activeTabId) ?? null,
    [tabs, activeTabId],
  );

  const isBookmarked = useMemo(() => {
    const norm = currentUrl.replace(/\/$/, "");
    return bookmarks.some((b) => b.url.replace(/\/$/, "") === norm);
  }, [bookmarks, currentUrl]);

  const toggleBookmark = () => {
    if (!currentUrl || currentUrl === "about:blank") return;
    const norm = currentUrl.replace(/\/$/, "");
    if (isBookmarked) {
      persistBookmarks(bookmarks.filter((b) => b.url.replace(/\/$/, "") !== norm));
      onNotify("已取消书签");
    } else {
      const title =
        (activeTab ? formatTabTitle(activeTab) : extractHost(currentUrl)) ||
        currentUrl;
      persistBookmarks([
        ...bookmarks,
        { title: title.slice(0, 24), url: currentUrl },
      ]);
      setShowBookmarksBar(true);
      onNotify("已添加到书签栏");
    }
  };

  const isHttps = currentUrl.startsWith("https://");

  return (
    <div
      ref={browserSurface}
      className={`fixed inset-0 z-50 flex items-center justify-center bg-black/40 backdrop-blur-[2px] transition-all ${maximized ? "p-0" : "p-3"
        }`}
    >
      <div
        className={`w-full h-full flex flex-col bg-white shadow-2xl overflow-hidden transition-all ${maximized
            ? "rounded-none border-0"
            : "max-w-[1440px] max-h-[920px] rounded-xl border border-[#C6C9CE]"
          }`}
      >
        <BrowserToolbar {...{
          profileId, profileName, exitIp, fingerprintTimezone, onClose, onNotify, connected, connecting,
          isLoading, setIsLoading, currentUrl, urlInput, setUrlInput, omniboxFocused, setOmniboxFocused,
          tabs, activeTabId, maximized, toggleFullscreen, showBookmarksBar, setShowBookmarksBar, bookmarks,
          zoomPct, omniboxRef, viewportSizeRef, persistBookmarks, connectBrowser, navigateTo, handleNewTab,
          handleCloseTab, applyZoom, isBookmarked, toggleBookmark, isHttps,
        }} />
        <BrowserViewport {...{
          profileId, initialUrl, oauthMode, onSubmitAuthCode, vmRunning, onStartVm, onNotify, connected,
          connecting, frameSrc, currentUrl, urlInput, authCodeInput, setAuthCodeInput, submittingCode,
          setSubmittingCode, errorMsg, contextMenu, setContextMenu, viewportRef, imgRef, imeInputRef,
          isComposingRef, lastHoverSentRef, focusViewportInput, connectBrowser, handleNewTab, handlePasteFromClipboard,
          sendCtrlCombo, sendMouse, handleWheel, handleContextMenu, handleViewportKeyDown, handleViewportKeyUp,
        }} />
      </div>
    </div>
  );
}
