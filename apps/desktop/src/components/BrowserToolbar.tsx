import { invoke } from "@tauri-apps/api/core";
import {
  ArrowLeft,
  ArrowRight,
  Bookmark,
  Copy,
  Globe,
  Home,
  Lock,
  Maximize2,
  Minimize2,
  Plus,
  RefreshCw,
  Search,
  ShieldCheck,
  Star,
  X,
  ZoomIn,
  ZoomOut
} from "lucide-react";
import { type BookmarkItem, type CdpTargetTab, formatTabTitle, SiteIcon } from "./browserModels";

interface Props {
  profileId: string;
  profileName: string;
  exitIp: string | null;
  fingerprintTimezone: string | undefined;
  onClose: () => void;
  onNotify: (msg: string, isError?: boolean) => void;
  connected: boolean;
  connecting: boolean;
  isLoading: boolean;
  setIsLoading: React.Dispatch<React.SetStateAction<boolean>>;
  currentUrl: string;
  urlInput: string;
  setUrlInput: React.Dispatch<React.SetStateAction<string>>;
  omniboxFocused: boolean;
  setOmniboxFocused: React.Dispatch<React.SetStateAction<boolean>>;
  tabs: CdpTargetTab[];
  activeTabId: string | null;
  maximized: boolean;
  toggleFullscreen: () => void;
  showBookmarksBar: boolean;
  setShowBookmarksBar: React.Dispatch<React.SetStateAction<boolean>>;
  bookmarks: BookmarkItem[];
  zoomPct: number;
  omniboxRef: React.RefObject<HTMLInputElement | null>;
  viewportSizeRef: React.RefObject<{ w: number; h: number; }>;
  persistBookmarks: (next: BookmarkItem[]) => void;
  connectBrowser: (targetId?: string, urlOverride?: string, openNewTab?: boolean, reuseBlank?: boolean) => Promise<void>;
  navigateTo: (raw: string) => Promise<void>;
  handleNewTab: (url?: string) => Promise<void>;
  handleCloseTab: (targetId: string) => Promise<void>;
  applyZoom: (nextPct: number) => Promise<void>;
  isBookmarked: boolean;
  toggleBookmark: () => void;
  isHttps: boolean;
}

export function BrowserToolbar({ profileId, profileName, exitIp, fingerprintTimezone, onClose, onNotify, connected, connecting,
  isLoading, setIsLoading, currentUrl, urlInput, setUrlInput, omniboxFocused, setOmniboxFocused,
  tabs, activeTabId, maximized, toggleFullscreen, showBookmarksBar, setShowBookmarksBar, bookmarks,
  zoomPct, omniboxRef, viewportSizeRef, persistBookmarks, connectBrowser, navigateTo, handleNewTab,
  handleCloseTab, applyZoom, isBookmarked, toggleBookmark, isHttps, }: Props) {
  return (<>
    {/* ROW 1: Authentic Chrome Tab Strip */}
    <div className="h-[40px] pt-[6px] px-2 bg-[#DEE1E6] flex items-end justify-between gap-2 select-none shrink-0">
      <div className="flex items-end min-w-0 flex-1 overflow-x-auto no-scrollbar">
        {tabs.map((tab, idx) => {
          const isActive = tab.id === activeTabId;
          const nextIsActive = tabs[idx + 1]?.id === activeTabId;
          return (
            <div
              key={tab.id}
              onClick={() => {
                if (!isActive) connectBrowser(tab.id);
              }}
              onAuxClick={(e) => {
                if (e.button === 1) {
                  e.preventDefault();
                  handleCloseTab(tab.id);
                }
              }}
              title={tab.url || tab.title}
              className={`group relative flex items-center gap-2 px-3 min-w-[115px] max-w-[230px] flex-1 basis-[175px] shrink-0 cursor-pointer transition-colors ${isActive
                  ? "h-[34px] bg-white text-[#202124] rounded-t-[10px] z-10 shadow-[0_-1px_2px_rgba(0,0,0,0.04)]"
                  : "h-[32px] mb-[2px] text-[#444746] rounded-[8px] hover:bg-[#EAECEF]/90"
                }`}
            >
              {/* Chrome active-tab bottom curved shoulders */}
              {isActive && (
                <>
                  <span className="pointer-events-none absolute -left-[8px] bottom-0 w-[8px] h-[8px] bg-[radial-gradient(circle_at_0_0,transparent_8px,#ffffff_8px)]" />
                  <span className="pointer-events-none absolute -right-[8px] bottom-0 w-[8px] h-[8px] bg-[radial-gradient(circle_at_100%_0,transparent_8px,#ffffff_8px)]" />
                </>
              )}

              {/* Tab Favicon / Loading Spinner */}
              <span className="shrink-0 flex items-center justify-center w-4 h-4">
                {isActive && isLoading ? (
                  <RefreshCw className="w-3.5 h-3.5 text-[#1A73E8] animate-spin" />
                ) : (
                  <SiteIcon url={tab.url || ""} className="w-3.5 h-3.5" />
                )}
              </span>

              {/* Live Page Title */}
              <span className="text-[12px] truncate flex-1 font-normal">
                {formatTabTitle(tab)}
              </span>

              {/* Per-Tab Close Button */}
              <button
                type="button"
                title="关闭标签页 (⌘W)"
                onClick={(e) => {
                  e.stopPropagation();
                  handleCloseTab(tab.id);
                }}
                className={`w-4 h-4 rounded-full flex items-center justify-center shrink-0 transition cursor-pointer ${isActive
                    ? "text-[#5F6368] hover:bg-[#E8EAED] hover:text-[#202124]"
                    : "opacity-0 group-hover:opacity-100 text-[#5F6368] hover:bg-[#D2D5DB]"
                  }`}
              >
                <X className="w-3 h-3" />
              </button>

              {/* Vertical hairline divider between inactive tabs */}
              {!isActive && !nextIsActive && idx < tabs.length - 1 && (
                <span className="pointer-events-none absolute right-0 top-1/2 -translate-y-1/2 w-[1px] h-4 bg-[#BFC3C9] group-hover:opacity-0" />
              )}
            </div>
          );
        })}

        {/* New Tab (+) Button */}
        {connected && (
          <button
            type="button"
            onClick={() => handleNewTab()}
            title="新建标签页 (⌘T)"
            className="ml-1.5 mb-[4px] w-7 h-7 rounded-full flex items-center justify-center text-[#444746] hover:bg-[#CFD3D9] transition shrink-0 cursor-pointer"
          >
            <Plus className="w-4 h-4" />
          </button>
        )}
      </div>

      {/* Right Chrome Window Controls + Compact Isolation Badge */}
      <div className="flex items-center gap-1.5 mb-[4px] shrink-0">
        <select key={profileId} aria-label="页面首选语言" title="页面首选语言（跟随节点会与节点地区一致；不是网页翻译）" disabled={!connected}
          defaultValue={localStorage.getItem(`page-language-${profileId}`) ?? "node"}
          className="h-6 rounded-full border border-[#C8CCD2] bg-white/75 px-2 text-[12px] font-medium text-[#3C4043] hover:bg-white focus:outline-none disabled:opacity-50 cursor-pointer"
          onChange={async e => {
            const select = e.currentTarget;
            const language = select.value;
            try {
              await invoke("vm_browser_language", { profileId, language });
              localStorage.setItem(`page-language-${profileId}`, language);
            } catch (err) {
              select.value = localStorage.getItem(`page-language-${profileId}`) ?? "node";
              onNotify(String(err), true);
            }
          }}>
          <option value="node">跟随节点</option><option value="zh">中文</option><option value="en">English</option>
        </select>
        <span
          title={`${profileName} · ${fingerprintTimezone ?? ""} · ${viewportSizeRef.current.w}×${viewportSizeRef.current.h}`}
          className="inline-flex items-center gap-1 rounded-full bg-white/75 border border-[#C8CCD2] px-2.5 py-0.5 text-[11px] text-[#3C4043]"
        >
          <ShieldCheck className="w-3 h-3 text-[#188038]" />
          <span className="font-medium max-w-[100px] truncate">
            {profileName}
          </span>
          <span className="text-[#5F6368] font-mono text-[10px]">
            {exitIp ? exitIp : "隔离网络"}
          </span>
        </span>

        <button
          type="button"
          onClick={toggleFullscreen}
          title={maximized ? "还原窗口大小" : "浏览器全屏"}
          className="w-7 h-7 rounded-full flex items-center justify-center text-[#444746] hover:bg-[#CFD3D9] transition cursor-pointer"
        >
          {maximized ? (
            <Minimize2 className="w-3.5 h-3.5" />
          ) : (
            <Maximize2 className="w-3.5 h-3.5" />
          )}
        </button>

        <button
          type="button"
          onClick={onClose}
          title="关闭浏览器窗口"
          className="w-7 h-7 rounded-full flex items-center justify-center text-[#444746] hover:bg-[#F2B8B5] hover:text-[#B3261E] transition cursor-pointer"
        >
          <X className="w-4 h-4" />
        </button>
      </div>
    </div>

    {/* ROW 2: Authentic Chrome Navigation Toolbar & Pill Omnibox */}
    <form
      onSubmit={(e) => {
        e.preventDefault();
        navigateTo(urlInput);
      }}
      className="h-[44px] px-2.5 bg-white border-b border-[#DADCE0] flex items-center gap-1 relative shrink-0"
    >
      {/* Back / Forward / Reload-or-Stop / Home */}
      <button
        type="button"
        title="返回 (⌘[)"
        onClick={() =>
          invoke("vm_browser_history", { profileId, delta: -1 }).catch(
            () => { },
          )
        }
        className="w-8 h-8 rounded-full flex items-center justify-center text-[#444746] hover:bg-[#F1F3F4] active:bg-[#E8EAED] transition cursor-pointer shrink-0"
      >
        <ArrowLeft className="w-4 h-4" />
      </button>
      <button
        type="button"
        title="前进 (⌘])"
        onClick={() =>
          invoke("vm_browser_history", { profileId, delta: 1 }).catch(
            () => { },
          )
        }
        className="w-8 h-8 rounded-full flex items-center justify-center text-[#444746] hover:bg-[#F1F3F4] active:bg-[#E8EAED] transition cursor-pointer shrink-0"
      >
        <ArrowRight className="w-4 h-4" />
      </button>
      <button
        type="button"
        title={isLoading ? "停止加载" : "重新加载 (⌘R)"}
        onClick={() => {
          if (isLoading) {
            invoke("vm_browser_stop", { profileId }).catch(() => { });
            setIsLoading(false);
          } else {
            invoke("vm_browser_reload", { profileId }).catch(() => { });
          }
        }}
        className="w-8 h-8 rounded-full flex items-center justify-center text-[#444746] hover:bg-[#F1F3F4] active:bg-[#E8EAED] transition cursor-pointer shrink-0"
      >
        {isLoading ? (
          <X className="w-4 h-4" />
        ) : (
          <RefreshCw className="w-3.5 h-3.5" />
        )}
      </button>
      <button
        type="button"
        title="主页 (claude.ai)"
        onClick={() => navigateTo("https://claude.ai")}
        className="w-8 h-8 rounded-full flex items-center justify-center text-[#444746] hover:bg-[#F1F3F4] active:bg-[#E8EAED] transition cursor-pointer shrink-0"
      >
        <Home className="w-3.5 h-3.5" />
      </button>

      {/* Chrome Pill Omnibox */}
      <div className="flex-1 h-[32px] mx-1 rounded-full bg-[#F1F3F4] hover:bg-[#EAECEF] focus-within:bg-white focus-within:ring-2 focus-within:ring-[#1A73E8] flex items-center px-3 gap-2 transition min-w-0">
        <span className="shrink-0 flex items-center justify-center text-[#5F6368]">
          {omniboxFocused &&
            !urlInput.includes(".") &&
            !urlInput.includes("://") ? (
            <Search className="w-3.5 h-3.5 text-[#5F6368]" />
          ) : isHttps ? (
            <Lock className="w-3.5 h-3.5 text-[#5F6368]" />
          ) : (
            <Globe className="w-3.5 h-3.5 text-[#5F6368]" />
          )}
        </span>

        <input
          ref={omniboxRef}
          value={urlInput}
          onFocus={(e) => {
            setOmniboxFocused(true);
            e.currentTarget.select();
          }}
          onBlur={() => setOmniboxFocused(false)}
          onChange={(e) => setUrlInput(e.target.value)}
          placeholder="在 Google 上搜索，或者输入一个网址"
          className="flex-1 min-w-0 bg-transparent text-[13px] text-[#202124] placeholder:text-[#70757A] focus:outline-none select-text"
        />

        {/* Copy URL */}
        <button
          type="button"
          title="复制当前网址"
          onClick={() => {
            navigator.clipboard
              ?.writeText(currentUrl || urlInput)
              .then(() => onNotify("已复制当前网址"))
              .catch(() => { });
          }}
          className="w-6 h-6 rounded-full flex items-center justify-center text-[#5F6368] hover:bg-[#E0E2E7] transition cursor-pointer shrink-0"
        >
          <Copy className="w-3 h-3" />
        </button>

        {/* Chrome Bookmark Star */}
        <button
          type="button"
          title={isBookmarked ? "移除书签" : "为此标签页添加书签"}
          onClick={toggleBookmark}
          className="w-6 h-6 rounded-full flex items-center justify-center hover:bg-[#E0E2E7] transition cursor-pointer shrink-0"
        >
          <Star
            className={`w-3.5 h-3.5 ${isBookmarked
                ? "text-[#1A73E8] fill-[#1A73E8]"
                : "text-[#5F6368]"
              }`}
          />
        </button>
      </div>

      {/* Right Chrome Utility Icons */}
      <div className="flex items-center gap-0.5 shrink-0">
        {zoomPct !== 100 && (
          <button
            type="button"
            title="点击重置缩放为 100% (⌘0)"
            onClick={() => applyZoom(100)}
            className="px-2 h-7 rounded-full text-[11px] font-medium text-[#1A73E8] bg-[#E8F0FE] hover:bg-[#D2E3FC] transition cursor-pointer"
          >
            {zoomPct}%
          </button>
        )}
        <button
          type="button"
          title="缩小页面 (⌘-)"
          onClick={() => applyZoom(zoomPct - 10)}
          className="w-8 h-8 rounded-full flex items-center justify-center text-[#444746] hover:bg-[#F1F3F4] transition cursor-pointer"
        >
          <ZoomOut className="w-3.5 h-3.5" />
        </button>
        <button
          type="button"
          title="放大页面 (⌘+)"
          onClick={() => applyZoom(zoomPct + 10)}
          className="w-8 h-8 rounded-full flex items-center justify-center text-[#444746] hover:bg-[#F1F3F4] transition cursor-pointer"
        >
          <ZoomIn className="w-3.5 h-3.5" />
        </button>
        <button
          type="button"
          title={showBookmarksBar ? "隐藏书签栏" : "显示书签栏"}
          onClick={() => setShowBookmarksBar((v) => !v)}
          className={`w-8 h-8 rounded-full flex items-center justify-center transition cursor-pointer ${showBookmarksBar
              ? "text-[#1A73E8] bg-[#E8F0FE]"
              : "text-[#444746] hover:bg-[#F1F3F4]"
            }`}
        >
          <Bookmark className="w-3.5 h-3.5" />
        </button>
        <button
          type="button"
          title="重新连接浏览器画面"
          onClick={() => connectBrowser(activeTabId ?? undefined)}
          disabled={connecting}
          className="px-2.5 h-7 rounded-full text-[11.5px] text-[#444746] hover:bg-[#F1F3F4] transition cursor-pointer disabled:opacity-50"
        >
          {connecting ? "连接中…" : "重连"}
        </button>
      </div>

      {/* Chrome Blue Loading Progress Strip */}
      {isLoading && (
        <div className="absolute left-0 right-0 bottom-0 h-[2px] bg-[#E8F0FE] overflow-hidden">
          <div className="h-full w-1/3 bg-[#1A73E8] animate-[pulse_1.1s_ease-in-out_infinite] translate-x-full" />
        </div>
      )}
    </form>

    {/* ROW 3: Optional Chrome Bookmarks Bar */}
    {showBookmarksBar && (
      <div className="h-[30px] px-3 bg-white border-b border-[#E0E2E7] flex items-center gap-1 overflow-x-auto select-none shrink-0">
        {bookmarks.map((bm) => (
          <div
            key={bm.url}
            onClick={() => navigateTo(bm.url)}
            title={bm.url}
            className="group inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-[11.5px] text-[#3C4043] hover:bg-[#F1F3F4] transition cursor-pointer shrink-0"
          >
            <SiteIcon url={bm.url} className="w-3 h-3 shrink-0" />
            <span className="max-w-[130px] truncate">{bm.title}</span>
            {!bm.builtin && (
              <button
                type="button"
                title="移除此书签"
                onClick={(e) => {
                  e.stopPropagation();
                  persistBookmarks(
                    bookmarks.filter((x) => x.url !== bm.url),
                  );
                }}
                className="opacity-0 group-hover:opacity-100 text-[#5F6368] hover:text-[#202124] cursor-pointer"
              >
                <X className="w-2.5 h-2.5" />
              </button>
            )}
          </div>
        ))}
      </div>
    )}

  </>);
}
