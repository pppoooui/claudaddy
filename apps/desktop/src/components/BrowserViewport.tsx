import { invoke } from "@tauri-apps/api/core";
import {
  Copy,
  ExternalLink
} from "lucide-react";
import { useEffect, useRef } from "react";
import { type ContextMenuState } from "./browserModels";

interface Props {
  profileId: string;
  initialUrl: string | null;
  oauthMode: boolean;
  onSubmitAuthCode: ((code: string) => Promise<void>) | undefined;
  vmRunning: boolean;
  onStartVm: () => Promise<boolean>;
  onNotify: (msg: string, isError?: boolean) => void;
  connected: boolean;
  connecting: boolean;
  frameSrc: string | null;
  currentUrl: string;
  urlInput: string;
  authCodeInput: string;
  setAuthCodeInput: React.Dispatch<React.SetStateAction<string>>;
  submittingCode: boolean;
  setSubmittingCode: React.Dispatch<React.SetStateAction<boolean>>;
  errorMsg: string | null;
  contextMenu: ContextMenuState | null;
  setContextMenu: React.Dispatch<React.SetStateAction<ContextMenuState | null>>;
  viewportRef: React.RefObject<HTMLDivElement | null>;
  imgRef: React.RefObject<HTMLImageElement | null>;
  imeInputRef: React.RefObject<HTMLInputElement | null>;
  isComposingRef: React.RefObject<boolean>;
  lastHoverSentRef: React.RefObject<number>;
  focusViewportInput: () => void;
  connectBrowser: (targetId?: string, urlOverride?: string, openNewTab?: boolean, reuseBlank?: boolean, reuseExistingHost?: boolean) => Promise<void>;
  handleNewTab: (url?: string) => Promise<void>;
  handlePasteFromClipboard: () => Promise<void>;
  sendCtrlCombo: (key: string, code: string, vk: number, shift?: boolean) => Promise<void>;
  sendMouse: (kind: string, e: MouseEvent | React.MouseEvent, extra?: { delta_x?: number; delta_y?: number; }) => void;
  handleWheel: (e: React.WheelEvent) => void;
  handleContextMenu: (e: React.MouseEvent) => Promise<void>;
  handleViewportKeyDown: (e: React.KeyboardEvent) => void;
  handleViewportKeyUp: (e: React.KeyboardEvent) => void;
}

export function BrowserViewport({ profileId, initialUrl, oauthMode, onSubmitAuthCode, vmRunning, onStartVm, onNotify, connected,
  connecting, frameSrc, currentUrl, urlInput, authCodeInput, setAuthCodeInput, submittingCode,
  setSubmittingCode, errorMsg, contextMenu, setContextMenu, viewportRef, imgRef, imeInputRef,
  isComposingRef, lastHoverSentRef, focusViewportInput, connectBrowser, handleNewTab, handlePasteFromClipboard,
  sendCtrlCombo, sendMouse, handleWheel, handleContextMenu, handleViewportKeyDown, handleViewportKeyUp, }: Props) {
  const mouseDownRef = useRef(false);
  const sendMouseRef = useRef(sendMouse);
  sendMouseRef.current = sendMouse;
  const windowMouseUpRef = useRef<((ev: MouseEvent) => void) | null>(null);

  useEffect(() => {
    return () => {
      if (windowMouseUpRef.current) {
        window.removeEventListener("mouseup", windowMouseUpRef.current);
        windowMouseUpRef.current = null;
      }
      mouseDownRef.current = false;
    };
  }, []);

  const detachWindowMouseUp = () => {
    if (windowMouseUpRef.current) {
      window.removeEventListener("mouseup", windowMouseUpRef.current);
      windowMouseUpRef.current = null;
    }
  };
  return (<>
    {/* Interactive Full-Bleed Chrome Viewport Canvas */}
    <div
      ref={viewportRef}
      className="flex-1 min-h-0 w-full bg-white overflow-hidden outline-none relative select-none"
    >
      {/* Invisible IME bridge input for native macOS Chinese/CJK composition & clipboard paste */}
      <input
        ref={imeInputRef}
        type="text"
        aria-label="Browser keyboard input"
        autoComplete="off"
        autoCorrect="off"
        autoCapitalize="off"
        spellCheck={false}
        onKeyDown={handleViewportKeyDown}
        onKeyUp={handleViewportKeyUp}
        onCompositionStart={() => {
          isComposingRef.current = true;
        }}
        onCompositionEnd={(e) => {
          isComposingRef.current = false;
          const txt = e.data;
          e.currentTarget.value = "";
          if (txt && connected) {
            invoke("vm_browser_key", {
              profileId,
              event: { kind: "insertText", text: txt },
            }).catch(() => { });
          }
        }}
        onInput={(e) => {
          const input = e.nativeEvent as InputEvent;
          if (!connected || isComposingRef.current || input.isComposing) return;
          const text = e.currentTarget.value;
          e.currentTarget.value = "";
          if (text && input.inputType !== "insertFromComposition" && input.inputType !== "insertCompositionText") {
            void invoke("vm_browser_key", { profileId, event: { kind: "insertText", text } }).catch(err => onNotify(String(err), true));
          }
        }}
        onPaste={(e) => {
          if (!connected) return;
          e.preventDefault();
          const txt = e.clipboardData.getData("text");
          if (txt) {
            invoke("vm_browser_key", {
              profileId,
              event: { kind: "insertText", text: txt },
            }).catch(() => { });
          }
        }}
        className="fixed opacity-0 pointer-events-none w-1 h-1 -left-10 -top-10"
      />

      {frameSrc ? (
        <img
          ref={imgRef}
          src={frameSrc}
          alt="Claudaddy Built-in Chrome Viewport"
          draggable={false}
          onMouseDown={(e) => {
            e.preventDefault();
            setContextMenu(null);
            focusViewportInput();
            mouseDownRef.current = true;
            detachWindowMouseUp();
            const onWinUp = (ev: MouseEvent) => {
              detachWindowMouseUp();
              if (!mouseDownRef.current) return;
              mouseDownRef.current = false;
              sendMouseRef.current("mouseReleased", ev);
            };
            windowMouseUpRef.current = onWinUp;
            window.addEventListener("mouseup", onWinUp);
            sendMouse("mousePressed", e);
          }}
          onMouseUp={(e) => {
            detachWindowMouseUp();
            if (!mouseDownRef.current) return;
            mouseDownRef.current = false;
            sendMouse("mouseReleased", e);
          }}
          onMouseMove={(e) => {
            if (e.buttons > 0) {
              sendMouse("mouseMoved", e);
            } else {
              const now = performance.now();
              if (now - lastHoverSentRef.current >= 35) {
                lastHoverSentRef.current = now;
                sendMouse("mouseMoved", e);
              }
            }
          }}
          onWheel={handleWheel}
          onContextMenu={handleContextMenu}
          className="w-full h-full object-fill cursor-default bg-white block"
        />
      ) : (
        <div className="h-full w-full flex items-center justify-center bg-[#F8F9FA]">
          <div className="max-w-md text-center space-y-3 p-6">
            <div className="text-sm font-medium text-[#202124]">
              {connecting
                ? "正在连接隔离虚拟机内置 Chromium…"
                : vmRunning
                  ? "正在加载页面画面…"
                  : "当前隔离虚拟机尚未启动"}
            </div>
            {errorMsg && (
              <div className="rounded-xl bg-[#FCE8E6] border border-[#F6AEA9] p-3 text-xs font-mono text-[#C5221F] break-all">
                {errorMsg}
              </div>
            )}
            <div className="flex items-center justify-center gap-2 pt-1">
              {!vmRunning && (
                <button
                  onClick={async () => {
                    await onStartVm();
                  }}
                  className="rounded-full bg-[#1A73E8] hover:bg-[#1557B0] text-white px-4 py-2 text-xs font-medium cursor-pointer"
                >
                  立即启动隔离 VM
                </button>
              )}
              <button
                onClick={() =>
                  connectBrowser(
                    undefined,
                    initialUrl || "https://claude.ai",
                    Boolean(initialUrl),
                    true,
                    Boolean(initialUrl),
                  )
                }
                className="rounded-full bg-[#202124] hover:bg-[#3C4043] text-white px-4 py-2 text-xs font-medium cursor-pointer"
              >
                重新连接
              </button>
            </div>
            <p className="text-[11px] text-[#5F6368]">
              此浏览器运行在隔离虚拟机内，与 Claude Code 的 Playwright / Chrome DevTools MCP 共享同一静态代理 IP 与登录态。
            </p>
          </div>
        </div>
      )}

      {/* Chrome-Style Right-Click Context Menu */}
      {contextMenu && (
        <div
          onMouseDown={(e) => e.stopPropagation()}
          style={{ left: contextMenu.clientX, top: contextMenu.clientY }}
          className="fixed z-[60] w-48 rounded-lg bg-white border border-[#DADCE0] shadow-xl py-1 text-[12.5px] text-[#202124]"
        >
          {contextMenu.linkUrl && (
            <>
              <button
                type="button"
                onClick={() => handleNewTab(contextMenu.linkUrl!)}
                className="w-full px-3 py-1.5 text-left hover:bg-[#F1F3F4] flex items-center gap-2 cursor-pointer"
              >
                <ExternalLink className="w-3.5 h-3.5 text-[#5F6368]" />
                在新标签页中打开链接
              </button>
              <button
                type="button"
                onClick={() => {
                  navigator.clipboard
                    ?.writeText(contextMenu.linkUrl!)
                    .then(() => onNotify("已复制链接地址"))
                    .catch(() => { });
                  setContextMenu(null);
                }}
                className="w-full px-3 py-1.5 text-left hover:bg-[#F1F3F4] flex items-center gap-2 cursor-pointer"
              >
                <Copy className="w-3.5 h-3.5 text-[#5F6368]" />
                复制链接地址
              </button>
              <div className="my-1 border-t border-[#E8EAED]" />
            </>
          )}

          {contextMenu.selectedText && (
            <button
              type="button"
              onClick={() => {
                navigator.clipboard
                  ?.writeText(contextMenu.selectedText)
                  .then(() => onNotify("已复制选中文本"))
                  .catch(() => { });
                setContextMenu(null);
              }}
              className="w-full px-3 py-1.5 text-left hover:bg-[#F1F3F4] flex items-center justify-between cursor-pointer"
            >
              <span>复制</span>
              <span className="text-[11px] text-[#80868B]">⌘C</span>
            </button>
          )}

          <button
            type="button"
            onClick={() => {
              setContextMenu(null);
              handlePasteFromClipboard();
            }}
            className="w-full px-3 py-1.5 text-left hover:bg-[#F1F3F4] flex items-center justify-between cursor-pointer"
          >
            <span>粘贴</span>
            <span className="text-[11px] text-[#80868B]">⌘V</span>
          </button>
          <button
            type="button"
            onClick={() => {
              setContextMenu(null);
              sendCtrlCombo("a", "KeyA", 65);
            }}
            className="w-full px-3 py-1.5 text-left hover:bg-[#F1F3F4] flex items-center justify-between cursor-pointer"
          >
            <span>全选</span>
            <span className="text-[11px] text-[#80868B]">⌘A</span>
          </button>

          <div className="my-1 border-t border-[#E8EAED]" />

          <button
            type="button"
            onClick={() => {
              setContextMenu(null);
              invoke("vm_browser_history", { profileId, delta: -1 }).catch(
                () => { },
              );
            }}
            className="w-full px-3 py-1.5 text-left hover:bg-[#F1F3F4] flex items-center justify-between cursor-pointer"
          >
            <span>返回</span>
            <span className="text-[11px] text-[#80868B]">⌘[</span>
          </button>
          <button
            type="button"
            onClick={() => {
              setContextMenu(null);
              invoke("vm_browser_history", { profileId, delta: 1 }).catch(
                () => { },
              );
            }}
            className="w-full px-3 py-1.5 text-left hover:bg-[#F1F3F4] flex items-center justify-between cursor-pointer"
          >
            <span>前进</span>
            <span className="text-[11px] text-[#80868B]">⌘]</span>
          </button>
          <button
            type="button"
            onClick={() => {
              setContextMenu(null);
              invoke("vm_browser_reload", { profileId }).catch(() => { });
            }}
            className="w-full px-3 py-1.5 text-left hover:bg-[#F1F3F4] flex items-center justify-between cursor-pointer"
          >
            <span>重新加载</span>
            <span className="text-[11px] text-[#80868B]">⌘R</span>
          </button>
          <button
            type="button"
            onClick={() => {
              navigator.clipboard
                ?.writeText(currentUrl || urlInput)
                .then(() => onNotify("已复制当前网址"))
                .catch(() => { });
              setContextMenu(null);
            }}
            className="w-full px-3 py-1.5 text-left hover:bg-[#F1F3F4] cursor-pointer"
          >
            复制当前网址
          </button>
        </div>
      )}
    </div>

    {/* Optional manual authorization code fallback bar during official OAuth login */}
    {oauthMode && onSubmitAuthCode && (
      <div className="px-4 py-2 bg-[#F8F9FA] border-t border-[#DADCE0] flex flex-wrap items-center justify-between gap-2 text-[12px] shrink-0">
        <span className="text-[#5F6368]">
          如遇 Google 快捷登录被拦截，可在网站提供该选项时改用邮箱验证码登录。若页面给出授权码，可在右侧提交。
        </span>
        <form
          onSubmit={async (e) => {
            e.preventDefault();
            if (!authCodeInput.trim() || submittingCode) return;
            setSubmittingCode(true);
            try {
              await onSubmitAuthCode(authCodeInput.trim());
              setAuthCodeInput("");
            } finally {
              setSubmittingCode(false);
            }
          }}
          className="flex items-center gap-1.5"
        >
          <input
            value={authCodeInput}
            onChange={(e) => setAuthCodeInput(e.target.value)}
            placeholder="粘贴官方授权码（可选）"
            className="w-56 rounded-full bg-white border border-[#DADCE0] px-3 py-1 text-xs font-mono text-[#202124] focus:outline-none focus:border-[#1A73E8]"
          />
          <button
            type="submit"
            disabled={submittingCode || !authCodeInput.trim()}
            className="rounded-full bg-[#1A73E8] hover:bg-[#1557B0] text-white px-3.5 py-1 text-xs font-medium cursor-pointer disabled:opacity-40"
          >
            {submittingCode ? "提交中…" : "提交授权码"}
          </button>
        </form>
      </div>
    )}
  </>);
}
