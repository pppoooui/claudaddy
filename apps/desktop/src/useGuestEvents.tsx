import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import type {
  ChatDisplayItem,
  VmAgentStatus
} from "./types";
import type { WorkspaceState } from "./useWorkspaceState";
import { summarizeLiveTool } from "./workspaceOptions";

type Props = Pick<WorkspaceState,
  "chatRequest" | "activeId" | "setAgentStatus" | "setActiveSessionId"
  | "setChatItems" | "setChatTodos" | "setStreamingText" | "setStreamingThinking"
  | "setChatStreaming" | "setStreamingLabel" | "setInstallingClaude" | "setInstallClaudeLog"
  | "setLoginInProgress" | "setLoginStatusText" | "setOauthUrl" | "setOauthModalMode"
  | "streamingTextRef" | "setShowVmBrowser" | "notify"
> & {
  refreshSessions: (pid: string) => Promise<void>;
  refreshAgentStatus: (pid: string) => Promise<void>;
};

export function useGuestEvents({ chatRequest, activeId, setAgentStatus, setActiveSessionId, setChatItems, setChatTodos, setStreamingText,
  setStreamingThinking, setChatStreaming, setStreamingLabel, setInstallingClaude, setInstallClaudeLog,
  setLoginInProgress, setLoginStatusText, setOauthUrl, setOauthModalMode, streamingTextRef,
  setShowVmBrowser, notify, refreshSessions, refreshAgentStatus, }: Props) {
  // Listen to guest agent NDJSON streams (install, official OAuth login, live chat)
  useEffect(() => {
    interface AgentStreamMsg {
      profile_id: string;
      request_id?: string;
      event: Record<string, unknown>;
    }
    let disposed = false;
    let chatReportedError = false;
    let unInstall: (() => void) | null = null;
    let unAuth: (() => void) | null = null;
    let unChat: (() => void) | null = null;

    listen<AgentStreamMsg>("vm-agent-install-event", (ev) => {
      if (disposed || ev.payload.profile_id !== activeId) return;
      const d = ev.payload.event;
      if (d.type === "log" && typeof d.text === "string") {
        setInstallClaudeLog(d.text.split("\n").pop() ?? d.text);
      } else if (d.type === "done" || d.type === "stream_end") {
        setInstallingClaude(false);
        if (d.status && typeof d.status === "object") {
          setAgentStatus({ ...(d.status as VmAgentStatus), available: true });
        } else if (activeId) {
          refreshAgentStatus(activeId);
        }
        if (d.ok) {
          setInstallClaudeLog(null);
          notify("官方原版 Claude Code 已安装就绪！");
        } else if (typeof d.error === "string") {
          setInstallClaudeLog(d.error);
          notify(d.error, true);
        }
      }
    }).then((fn) => {
      if (disposed) fn();
      else unInstall = fn;
    });

    listen<AgentStreamMsg>("vm-agent-auth-event", (ev) => {
      if (disposed || ev.payload.profile_id !== activeId) return;
      const d = ev.payload.event;
      if (d.type === "auth_url" && typeof d.url === "string") {
        setOauthUrl(d.url);
        setOauthModalMode(true);
        setShowVmBrowser(true);
        setLoginStatusText("已在隔离浏览器中打开官方 claude.ai 授权页，请完成登录…");
      } else if (d.type === "log" && typeof d.text === "string") {
        const line = d.text.split("\n").filter(Boolean).pop() ?? "";
        if (line && !line.startsWith("http")) {
          setLoginStatusText(line.slice(0, 140));
        }
      } else if (d.type === "done" || d.type === "stream_end") {
        setLoginInProgress(false);
        if (d.status && typeof d.status === "object") {
          setAgentStatus({ ...(d.status as VmAgentStatus), available: true });
        } else if (activeId) {
          refreshAgentStatus(activeId);
        }
        if (d.ok) {
          setShowVmBrowser(false);
          setOauthModalMode(false);
          setOauthUrl(null);
          setLoginStatusText(null);
          notify("已成功登录官方 Claude 账号！");
        } else if (typeof d.error === "string") {
          setLoginStatusText(d.error);
          notify(d.error, true);
        }
      }
    }).then((fn) => {
      if (disposed) fn();
      else unAuth = fn;
    });

    listen<AgentStreamMsg>("vm-agent-chat-event", (ev) => {
      if (disposed || ev.payload.profile_id !== activeId) return;
      if (disposed || !chatRequest.current || chatRequest.current !== ev.payload.request_id) return;
      const d = ev.payload.event;
      const t = String(d.type ?? "");

      if (t === "system" && typeof d.session_id === "string") {
        setActiveSessionId(d.session_id);
        return;
      }

      if (t === "stream_event") {
        const inner = d.event as Record<string, unknown> | undefined;
        if (!inner) return;
        if (inner.type === "content_block_delta") {
          const delta = inner.delta as Record<string, unknown> | undefined;
          if (delta?.type === "text_delta" && typeof delta.text === "string") {
            const nextText = streamingTextRef.current + delta.text;
            streamingTextRef.current = nextText;
            setStreamingText(nextText);
          } else if (
            delta?.type === "thinking_delta" &&
            typeof delta.thinking === "string"
          ) {
            setStreamingThinking((prev) => prev + delta.thinking);
          }
        } else if (inner.type === "content_block_start") {
          const blk = inner.content_block as Record<string, unknown> | undefined;
          if (blk?.type === "tool_use" && typeof blk.name === "string") {
            setStreamingLabel(`正在调用 ${blk.name}…`);
          }
        }
        return;
      }

      if (t === "assistant") {
        const msg = d.message as { content?: Array<Record<string, unknown>> } | undefined;
        const blocks = Array.isArray(msg?.content) ? msg.content : [];
        if (blocks.length > 0) {
          streamingTextRef.current = "";
          setStreamingText("");
          setStreamingThinking("");
          const newItems: ChatDisplayItem[] = [];
          for (const blk of blocks) {
            if (blk.type === "thinking" && typeof blk.thinking === "string" && blk.thinking.trim()) {
              newItems.push({
                id: `th-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
                role: "assistant",
                kind: "thinking",
                text: blk.thinking,
              });
            } else if (blk.type === "text" && typeof blk.text === "string" && blk.text.trim()) {
              newItems.push({
                id: `tx-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
                role: "assistant",
                kind: "text",
                text: blk.text,
              });
            } else if (blk.type === "tool_use") {
              const toolName = String(blk.name ?? "Tool");
              const toolInput = (blk.input ?? {}) as Record<string, unknown>;
              if (toolName === "TodoWrite" && Array.isArray(toolInput.todos)) {
                setChatTodos(
                  (toolInput.todos as Array<Record<string, unknown>>).map((td) => ({
                    content: String(td.content ?? td.activeForm ?? ""),
                    status: String(td.status ?? "pending"),
                  })),
                );
              }
              const s = summarizeLiveTool(toolName, toolInput);
              setStreamingLabel(s.activeText);
              newItems.push({
                id: String(blk.id ?? `tool-${Date.now()}-${Math.random()}`),
                role: "assistant",
                kind: "tool",
                tool_name: toolName,
                label: s.label,
                detail: s.detail,
                added: s.added,
                removed: s.removed,
                done: false,
                is_error: false,
              });
            }
          }
          if (newItems.length > 0) {
            setChatItems((prev) => [...prev, ...newItems]);
          }
        }
        return;
      }

      if (t === "user") {
        const msg = d.message as { content?: Array<Record<string, unknown>> } | undefined;
        const blocks = Array.isArray(msg?.content) ? msg.content : [];
        for (const blk of blocks) {
          if (blk.type === "tool_result" && typeof blk.tool_use_id === "string") {
            const toolId = blk.tool_use_id;
            const rawOut =
              typeof blk.content === "string"
                ? blk.content
                : Array.isArray(blk.content)
                  ? (blk.content as Array<Record<string, unknown>>)
                    .map((c) => (typeof c.text === "string" ? c.text : ""))
                    .join("\n")
                  : "";
            const isErr = Boolean(blk.is_error);
            setChatItems((prev) =>
              prev.map((it) =>
                it.id === toolId
                  ? {
                    ...it,
                    done: true,
                    is_error: isErr,
                    result_preview: rawOut.slice(0, 4000),
                  }
                  : it,
              ),
            );
          }
        }
        return;
      }

      if (t === "result") {
        if (typeof d.session_id === "string") {
          setActiveSessionId(d.session_id);
        }
        if (d.is_error && typeof d.result === "string" && d.result.trim()) {
          setChatItems((prev) => [
            ...prev,
            {
              id: `err-${Date.now()}`,
              role: "assistant",
              kind: "error",
              text: d.result as string,
            },
          ]);
        }
        return;
      }

      if (t === "error" && typeof d.message === "string") {
        chatReportedError = true;
        setChatItems((prev) => [
          ...prev,
          {
            id: `err-${Date.now()}`,
            role: "assistant",
            kind: "error",
            text: d.message as string,
          },
        ]);
        return;
      }

      if (t === "stream_end") {
        chatRequest.current = null;
        if (!chatReportedError && !d.cancelled && typeof d.exit_code === "number" && d.exit_code !== 0) {
          const text = String(d.stderr || `Claude 退出码 ${d.exit_code}`);
          setChatItems(prev => [...prev, { id: crypto.randomUUID(), role: "assistant", kind: "error", text }]);
        }
        chatReportedError = false;
        const leftover = streamingTextRef.current.trim();
        streamingTextRef.current = "";
        if (leftover) {
          setChatItems((prev) => [
            ...prev,
            {
              id: `tx-end-${Date.now()}`,
              role: "assistant",
              kind: "text",
              text: leftover,
            },
          ]);
        }
        setStreamingText("");
        setStreamingThinking("");
        setStreamingLabel("");
        setChatStreaming(false);
        if (activeId) {
          refreshSessions(activeId);
        }
      }
    }).then((fn) => {
      if (disposed) fn();
      else unChat = fn;
    });

    return () => {
      disposed = true;
      unInstall?.();
      unAuth?.();
      unChat?.();
    };
  }, [activeId, notify, refreshAgentStatus, refreshSessions]);


}
