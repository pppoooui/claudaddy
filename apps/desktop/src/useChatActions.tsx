import { invoke } from "@tauri-apps/api/core";
import { useRef } from "react";
import type {
  BridgeExecOutput,
  NativeSessionSummary,
  NativeSessionTranscript,
  ProfileView
} from "./types";
import type { WorkspaceState } from "./useWorkspaceState";

type Props = Pick<WorkspaceState,
  "chatStreaming" | "setSelectedDir" | "chatRequest" | "currentProfile"
  | "selectedDir" | "setViewMode" | "activeSessionId" | "setActiveSessionId"
  | "activeSessionTitle" | "setActiveSessionTitle" | "setChatItems" | "setChatTodos"
  | "setStreamingText" | "setStreamingThinking" | "setChatStreaming" | "setStreamingLabel"
  | "streamingTextRef"
  | "chatModel" | "chatPermMode" | "setBridgeTestOutput" | "notify"
> & {
  activeProfile: ProfileView | null;
};

export function useChatActions({ chatStreaming, setSelectedDir, chatRequest, currentProfile, selectedDir, setViewMode, activeSessionId, setActiveSessionId, activeSessionTitle, setActiveSessionTitle,
  setChatItems, setChatTodos, setStreamingText, setStreamingThinking, setChatStreaming, setStreamingLabel,
  streamingTextRef, chatModel, chatPermMode, setBridgeTestOutput, notify, activeProfile, }: Props) {
  const selection = useRef(0);
  const streamActive = useRef(chatStreaming);
  streamActive.current = chatStreaming;
  const currentDirectory = useRef(selectedDir);
  currentDirectory.current = selectedDir;
  const resumeDir = useRef<{ profile: string; session: string; cwd: string } | null>(null);
  const resetConversation = () => {
    ++selection.current;
    resumeDir.current = null;
    setActiveSessionId(null);
    setActiveSessionTitle("");
    setChatItems([]);
    setChatTodos([]);
    streamingTextRef.current = "";
    setStreamingText("");
    setStreamingThinking("");
  };

  const handleNewSession = () => {
    if (chatStreaming || chatRequest.current) { notify("请先停止当前回复"); return; }
    resetConversation();
    setViewMode("gui");
  };

  const handleSelectDirectory = (dir: string | null) => {
    if (streamActive.current || chatRequest.current) { notify("请先停止当前回复"); return; }
    if (dir === currentDirectory.current) {
      ++selection.current;
      return;
    }
    resetConversation();
    setSelectedDir(dir);
  };

  const handleSelectSession = async (session: NativeSessionSummary) => {
    if (!activeProfile) return;
    if (chatStreaming || chatRequest.current) { notify("请先停止当前回复"); return; }
    const sequence = ++selection.current;
    setViewMode("gui");

    try {
      const data = await invoke<NativeSessionTranscript>(
        "vm_agent_get_session",
        {
          profileId: activeProfile.id,
          sessionId: session.session_id,
        },
      );
      if (currentProfile.current !== activeProfile.id || sequence !== selection.current) return;
      const mount = activeProfile.project_mounts.find(m => m.guest_path === data.cwd || data.cwd.startsWith(m.guest_path + "/"));
      if (!mount && data.cwd !== "/workspace" && data.cwd !== "/root") {
        notify("历史会话的工作目录已取消授权", true);
        return;
      }
      resumeDir.current = { profile: activeProfile.id, session: session.session_id, cwd: data.cwd };
      setSelectedDir(mount?.host_path ?? null);
      setActiveSessionId(session.session_id);
      setActiveSessionTitle(session.title);
      setChatItems(data.items ?? []);
      setChatTodos(data.todos ?? []);
    } catch (err) {
      if (currentProfile.current !== activeProfile.id || sequence !== selection.current) return;
      notify(`加载历史会话失败: ${String(err)}`, true);
    }
  };

  const handleSendPrompt = async (prompt: string, original?: string): Promise<boolean> => {
    if (!activeProfile) return false;
    if (chatRequest.current) return false;
    const targetProfileId = activeProfile.id;
    const mount = activeProfile.project_mounts.find(m => m.host_path === selectedDir);
    const resumed = resumeDir.current;
    const guestCwd = activeSessionId && resumed?.session === activeSessionId && resumed.profile === targetProfileId
      ? resumed.cwd : mount?.guest_path;
    if (selectedDir && !mount) { notify("所选目录已取消授权", true); return false; }
    ++selection.current;
    const requestId = crypto.randomUUID();
    chatRequest.current = requestId;
    if (!activeSessionTitle) {
      setActiveSessionTitle(
        prompt.length > 36 ? `${prompt.slice(0, 36)}…` : prompt,
      );
    }
    setChatItems((prev) => [
      ...prev,
      {
        id: `u-${Date.now()}`,
        role: "user",
        kind: "text",
        text: original ?? prompt,
      },
    ]);
    setChatStreaming(true);
    streamingTextRef.current = "";
    setStreamingText("");
    setStreamingThinking("");
    setStreamingLabel("正在思考与处理…");

    try {
      await invoke("vm_agent_chat_send", {
        profileId: targetProfileId,
        requestId,
        prompt,
        isolatedCode: original !== undefined,
        sessionId: activeSessionId,
        cwd: guestCwd,
        model: chatModel,
        permissionMode: chatPermMode,
      });
      return true;
    } catch (err) {
      if (currentProfile.current !== targetProfileId || chatRequest.current !== requestId) return false;
      chatRequest.current = null;
      streamingTextRef.current = "";
      setStreamingText("");
      setStreamingThinking("");
      setChatStreaming(false);
      setStreamingLabel("");
      const msg = String(err);
      setChatItems((prev) => [
        ...prev,
        {
          id: `err-${Date.now()}`,
          role: "assistant",
          kind: "error",
          text: msg,
        },
      ]);
      notify(`发送失败: ${msg}`, true);
      return false;
    }
  };

  const handleAbortChat = async () => {
    if (!activeProfile) return;
    const targetProfileId = activeProfile.id;
    chatRequest.current = null;
    streamingTextRef.current = "";
    setStreamingText("");
    setStreamingThinking("");
    setChatStreaming(false);
    setStreamingLabel("");
    try {
      await invoke("vm_agent_chat_abort", { profileId: targetProfileId });
    } catch {
      // Ignore
    }
  };

  const handleTestAppleBridge = async () => {
    if (!activeProfile) return;
    const targetProfileId = activeProfile.id;
    try {
      const out = await invoke<BridgeExecOutput>("test_apple_bridge", {
        profileId: targetProfileId,
      });
      if (currentProfile.current !== targetProfileId) return;
      setBridgeTestOutput(out);
      notify("Apple 白名单桥接验证成功");
    } catch (err) {
      if (currentProfile.current !== targetProfileId) return;
      notify(`Apple 桥接测试失败: ${String(err)}`, true);
    }
  };

  const handleOpenSystemTerminal = async () => {
    if (!activeProfile) return;
    const targetProfileId = activeProfile.id;
    try {
      await invoke("open_in_system_terminal", {
        profileId: targetProfileId,
        cwd: selectedDir,
      });
      if (currentProfile.current !== targetProfileId) return;
      notify("已在 macOS 系统终端打开并注入代理地址");
    } catch (err) {
      if (currentProfile.current !== targetProfileId) return;
      notify(`打开系统终端失败: ${String(err)}`, true);
    }
  };
  return {
    handleSelectDirectory, handleNewSession, handleSelectSession, handleSendPrompt, handleAbortChat, handleTestAppleBridge,
    handleOpenSystemTerminal,
  };
}
