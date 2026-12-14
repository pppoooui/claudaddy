import {
  X
} from "lucide-react";
import { VmBrowserModal } from "./components/VmBrowserModal";
import type {
  ProfileView
} from "./types";
import type { WorkspaceState } from "./useWorkspaceState";
import { TIMEZONE_GROUPS, displayVmName, isUtcPlusEightTimezone } from "./workspaceOptions";

type Props = Pick<WorkspaceState,
  "oauthUrl" | "setOauthUrl" | "oauthModalMode" | "setOauthModalMode"
  | "showCreateModal" | "setShowCreateModal" | "showVmBrowser" | "setShowVmBrowser"
  | "subNodes" | "newProfileId" | "setNewProfileId" | "newProfileName"
  | "setNewProfileName" | "newProfileTimezone" | "setNewProfileTimezone" | "newProfileReuseTransFrom"
  | "setNewProfileReuseTransFrom" | "newProfileProxy" | "setNewProfileProxy"
  | "newProfileSubNodeId" | "setNewProfileSubNodeId" | "newProfileKey"
  | "setNewProfileKey" | "toast" | "notify"
> & {
  activeProfile: ProfileView;
  refreshAgentStatus: (pid: string) => Promise<void>;
  handleCreateProfile: () => Promise<void>;
  handleStartVm: () => Promise<boolean>;
  handleSubmitAuthCode: (code: string) => Promise<void>;
  vmRunning: boolean;
  activeVmTaggedLabel: string;
  savedTranslationSources: { profile: ProfileView; vmNum: number; }[];
};

export function WorkspaceDialogs({ oauthUrl, setOauthUrl, oauthModalMode, setOauthModalMode, showCreateModal, setShowCreateModal,
  showVmBrowser, setShowVmBrowser, subNodes, newProfileId, setNewProfileId, newProfileName,
  setNewProfileName, newProfileTimezone, setNewProfileTimezone, newProfileReuseTransFrom, setNewProfileReuseTransFrom,
  newProfileProxy, setNewProfileProxy, newProfileSubNodeId, setNewProfileSubNodeId, newProfileKey, setNewProfileKey, toast, notify, activeProfile,
  refreshAgentStatus, handleCreateProfile, handleStartVm, handleSubmitAuthCode, vmRunning,
  activeVmTaggedLabel, savedTranslationSources, }: Props) {
  return (<>
    {/* Interactive VM Chromium Browser Modal (also drives Official Claude OAuth Login) */}
    {showVmBrowser && (
      <VmBrowserModal
        profileId={activeProfile.id}
        profileName={activeVmTaggedLabel}
        exitIp={activeProfile.last_exit_ip}
        fingerprintTimezone={activeProfile.fingerprint.timezone}
        initialViewportWidth={activeProfile.fingerprint.viewport_width}
        initialViewportHeight={activeProfile.fingerprint.viewport_height}
        initialUrl={oauthUrl}
        oauthMode={oauthModalMode}
        onSubmitAuthCode={oauthModalMode ? handleSubmitAuthCode : undefined}
        vmRunning={vmRunning}
        onClose={() => {
          setShowVmBrowser(false);
          setOauthUrl(null);
          if (oauthModalMode) {
            setOauthModalMode(false);
            refreshAgentStatus(activeProfile.id);
          }
        }}
        onStartVm={handleStartVm}
        onNotify={notify}
      />
    )}

    {/* Clean Light Create VM Modal */}
    {showCreateModal && (
      <div
        onClick={() => setShowCreateModal(false)}
        className="fixed inset-0 z-50 flex items-center justify-center bg-black/30 backdrop-blur-[2px]"
      >
        <div
          onClick={(e) => e.stopPropagation()}
          className="w-[460px] max-w-[92vw] rounded-2xl bg-white border border-[#E5E3DC] p-5 shadow-2xl space-y-4 select-text"
        >
          <div className="flex items-center justify-between">
            <h2 className="text-[15px] font-semibold text-[#1F1E1D]">
              新建独立隔离虚拟机
            </h2>
            <button
              type="button"
              onClick={() => setShowCreateModal(false)}
              className="p-1 rounded-lg text-[#6B6862] hover:bg-[#F3F1EC] cursor-pointer"
            >
              <X className="w-4 h-4" />
            </button>
          </div>
          <div className="space-y-3 text-xs">
            <div className="grid grid-cols-2 gap-3">
              <div>
                <label className="block text-[#57544F] mb-1">
                  虚拟机标识（如 work-us）
                </label>
                <input
                  value={newProfileId}
                  onChange={(e) => setNewProfileId(e.target.value)}
                  placeholder="work-us"
                  className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                />
              </div>
              <div>
                <label className="block text-[#57544F] mb-1">虚拟机名称</label>
                <input
                  value={newProfileName}
                  onChange={(e) => setNewProfileName(e.target.value)}
                  placeholder="美国工作虚拟机"
                  className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                />
              </div>
            </div>

            <div>
              <label className="block text-[#57544F] mb-1">
                默认地区与时区（自动同步 Locale 与浏览器语言）
              </label>
              <select
                value={newProfileTimezone}
                onChange={(e) => setNewProfileTimezone(e.target.value)}
                className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
              >
                {TIMEZONE_GROUPS.map((grp) => (
                  <optgroup key={grp.group} label={grp.group}>
                    {grp.options
                      .filter((opt) => !isUtcPlusEightTimezone(opt.timezone))
                      .map((opt) => (
                        <option key={opt.timezone} value={opt.timezone}>
                          {opt.label}
                        </option>
                      ))}
                  </optgroup>
                ))}
              </select>
            </div>

            <div className="space-y-1.5">
              <label className="flex items-center justify-between text-[#57544F]">
                <span>翻译 API Key（可选，存入钥匙串）</span>
                {savedTranslationSources.length > 0 &&
                  newProfileReuseTransFrom !== "__new__" &&
                  newProfileReuseTransFrom !== "__none__" && (
                    <span className="text-[10px] text-[#1D7A4C]">
                      已自动复用历史记录
                    </span>
                  )}
              </label>
              {savedTranslationSources.length > 0 ? (
                <>
                  <select
                    value={newProfileReuseTransFrom}
                    onChange={(e) =>
                      setNewProfileReuseTransFrom(e.target.value)
                    }
                    className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                  >
                    {savedTranslationSources.map(({ profile: src, vmNum }) => (
                      <option key={src.id} value={src.id}>
                        复用 #{vmNum} {displayVmName(src.name)} ·{" "}
                        {src.translation_provider === "deepseek"
                          ? "DeepSeek"
                          : src.translation_model}
                        {src.translator_key_preview
                          ? ` (${src.translator_key_preview})`
                          : ""}
                      </option>
                    ))}
                    <option value="__new__">填入新的 API Key…</option>
                    <option value="__none__">暂不配置翻译 Key</option>
                  </select>
                  {newProfileReuseTransFrom === "__new__" && (
                    <input
                      type="password"
                      value={newProfileKey}
                      onChange={(e) => setNewProfileKey(e.target.value)}
                      placeholder="sk-..."
                      className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                    />
                  )}
                </>
              ) : (
                <input
                  type="password"
                  value={newProfileKey}
                  onChange={(e) => setNewProfileKey(e.target.value)}
                  placeholder="sk-..."
                  className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                />
              )}
            </div>

            <div className="space-y-1.5">
              <label className="block text-[#57544F]">
                独立代理或节点链接（可选，支持 vless:// · vmess:// · trojan:// · ss:// · hy2:// · ip:port:user:pass）
              </label>
              {subNodes.length > 0 && (
                <select
                  value={
                    subNodes.some((n) => n.node_id === newProfileSubNodeId)
                      ? newProfileSubNodeId
                      : ""
                  }
                  onChange={(e) => {
                    setNewProfileSubNodeId(e.target.value);
                    if (e.target.value) setNewProfileProxy("");
                  }}
                  className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                >
                  <option value="">
                    从已导入订阅快速选节点（共 {subNodes.length} 个）…
                  </option>
                  {subNodes.map((node, idx) => (
                    <option key={`${node.node_id}-${idx}`} value={node.node_id}>
                      [{node.protocol}] {node.name} ({node.server}:{node.port})
                    </option>
                  ))}
                </select>
              )}
              <input
                type="password"
                value={newProfileProxy}
                onChange={(e) => {
                  setNewProfileProxy(e.target.value);
                  if (e.target.value.trim()) setNewProfileSubNodeId("");
                }}
                placeholder={
                  newProfileSubNodeId
                    ? "已从上方订阅列表选择节点（输入新链接将覆盖）"
                    : "vless://... 或 trojan://... 或 203.0.113.10:1080:user:pass"
                }
                className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
              />
            </div>
          </div>
          <div className="flex justify-end gap-2 pt-2">
            <button
              type="button"
              onClick={() => setShowCreateModal(false)}
              className="rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#57544F] px-3.5 py-1.5 text-xs cursor-pointer"
            >
              取消
            </button>
            <button
              type="button"
              onClick={handleCreateProfile}
              className="rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-4 py-1.5 text-xs font-medium cursor-pointer"
            >
              创建虚拟机
            </button>
          </div>
        </div>
      </div>
    )}

    {/* Subtle Floating Toast */}
    {toast && (
      <div
        className={`fixed bottom-4 right-4 z-50 max-w-md rounded-xl px-4 py-2.5 text-xs font-medium shadow-lg border ${toast.isError
            ? "bg-[#FDF2F2] border-[#F5C6C6] text-[#B42318]"
            : "bg-[#1F1E1D] border-[#33312E] text-[#FAF9F6]"
          }`}
      >
        {toast.text}
      </div>
    )}
  </>);
}
