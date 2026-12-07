import {
  Activity,
  Check,
  ChevronDown,
  ChevronRight,
  Fingerprint,
  Link2,
  RefreshCw,
  Save,
  Search
} from "lucide-react";
import type {
  ProfileView,
  SubscriptionNodeItem
} from "./types";
import type { WorkspaceState } from "./useWorkspaceState";

type Props = Pick<WorkspaceState,
  "settingsTab" | "proxyEnabled" | "setProxyEnabled" | "proxySpecInput"
  | "setProxySpecInput" | "killSwitch" | "setKillSwitch" | "directNetStep"
  | "setDirectNetStep" | "probeResult" | "probing" | "showSubImporter"
  | "setShowSubImporter" | "subInput" | "setSubInput" | "subFetchProxy" | "setSubFetchProxy" | "subNodes"
  | "subHasSavedUrl" | "subUrlPreview" | "subUpdatedAtMs"
  | "setSubNodes" | "subSearch" | "setSubSearch" | "subLoading"
  | "applyingNodeUri" | "pendingUtc8" | "setPendingUtc8" | "tzStep"
  | "setTzStep" | "syncUpstreamOnRegion" | "setSyncUpstreamOnRegion"
> & {
  activeProfile: ProfileView;
  handleParseSubscription: (useSavedUrl?: boolean) => Promise<void>;
  handleClearSubscription: () => Promise<void>;
  handleApplySubscriptionNode: (node: SubscriptionNodeItem) => Promise<void>;
  handleSaveProxy: () => Promise<void>;
  handleConfirmDirectNetwork: () => Promise<void>;
  handleProbeProxy: () => Promise<void>;
  handleApplyProbeRegion: () => Promise<void>;
  handleConfirmUtc8Step: () => Promise<void>;
  filteredSubNodes: SubscriptionNodeItem[];
};

export function NetworkSettings({ settingsTab, proxyEnabled, setProxyEnabled, proxySpecInput, setProxySpecInput, killSwitch,
  setKillSwitch, directNetStep, setDirectNetStep, probeResult, probing, showSubImporter, setShowSubImporter,
  subInput, setSubInput, subFetchProxy, setSubFetchProxy, subNodes, subHasSavedUrl, subUrlPreview, subUpdatedAtMs, subSearch, setSubSearch, subLoading, applyingNodeUri,
  pendingUtc8, setPendingUtc8, tzStep, setTzStep, syncUpstreamOnRegion, setSyncUpstreamOnRegion,
  activeProfile, handleParseSubscription, handleClearSubscription, handleApplySubscriptionNode, handleSaveProxy, handleConfirmDirectNetwork,
  handleProbeProxy, handleApplyProbeRegion, handleConfirmUtc8Step, filteredSubNodes, }: Props) {
  return (<>
    {/* TAB 2: Network & Exit IP (Static Residential / Server IP / 2-Step Confirmed Host Direct) */}
    {settingsTab === "proxy" && (
      <>
        {/* Mode 1: Independent Proxy IP (Residential / Server IP / Local Proxy) */}
        <div className="rounded-xl bg-[#FAF9F6] border border-[#ECEAE3] p-4 space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <label className="inline-flex items-center gap-2 text-[13px] font-medium text-[#1F1E1D] cursor-pointer">
              <input
                type="checkbox"
                checked={proxyEnabled}
                onChange={(e) => {
                  const next = e.target.checked;
                  setProxyEnabled(next);
                  if (next) {
                    setKillSwitch(true);
                    setDirectNetStep(0);
                  }
                }}
                className="rounded accent-[#D97757]"
              />
              使用独立代理 / 节点（VLESS / VMess / Trojan / SS / Hy2 / 静态住宅 IP）
            </label>
            <label className="inline-flex items-center gap-2 text-[12px] text-[#1D7A4C] cursor-pointer">
              <input
                type="checkbox"
                checked={killSwitch}
                onChange={(e) => setKillSwitch(e.target.checked)}
                className="rounded accent-[#1D7A4C]"
              />
              Kill Switch 断线即断网
            </label>
          </div>

          {/* Dedicated Current Selected Node / IP Summary Row (visible immediately without probing) */}
          {activeProfile.static_proxy_enabled && activeProfile.static_proxy_preview && (
            <div className="rounded-xl border border-[#E6E4DD] bg-white px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-2">
              <div className="min-w-0 flex-1 flex items-center gap-2">
                <span className="shrink-0 inline-flex items-center rounded-full bg-[#FDF3EF] border border-[#F2CFC2] px-2 py-0.5 text-[10.5px] font-medium text-[#B85435]">
                  当前已选
                </span>
                <span
                  className="text-[12px] font-mono font-medium text-[#1F1E1D] truncate"
                  title={activeProfile.static_proxy_preview}
                >
                  {activeProfile.static_proxy_preview}
                </span>
              </div>
              <div className="flex items-center gap-1.5 shrink-0 text-[11px] font-mono">
                {(probeResult?.exit_ip ?? activeProfile.last_exit_ip) && (
                  <span className="rounded-md bg-[#F5F4F0] px-2 py-0.5 text-[#3D3A36]">
                    出口 {probeResult?.exit_ip ?? activeProfile.last_exit_ip}
                    {(probeResult?.country_code ?? activeProfile.last_country_code)
                      ? ` · ${probeResult?.country_code ?? activeProfile.last_country_code}`
                      : ""}
                  </span>
                )}
                {(probeResult?.is_isp ?? activeProfile.last_ip_is_isp) === true ? (
                  <span className="inline-flex items-center gap-0.5 rounded-md bg-[#EDF7F0] border border-[#CBEAD5] px-2 py-0.5 text-[#1D7A4C] font-sans font-medium">
                    住宅 ISP
                    <Check className="w-3 h-3 stroke-[2.6]" />
                  </span>
                ) : (probeResult?.is_isp ?? activeProfile.last_ip_is_isp) === false ? (
                  <span className="inline-flex items-center gap-0.5 rounded-md bg-[#FFF8EB] border border-[#F2D59B] px-2 py-0.5 text-[#9A6700] font-sans font-medium">
                    服务器 IP
                    <Check className="w-3 h-3 stroke-[2.6]" />
                  </span>
                ) : null}
              </div>
            </div>
          )}

          <div>
            <label className="flex items-center justify-between gap-2 text-[12px] text-[#57544F] mb-1.5">
              <span>
                节点链接或代理地址（支持 vless:// · vmess:// · trojan:// · ss:// · hysteria2:// · socks5:// · ip:port:user:pass）
              </span>
              {activeProfile.static_proxy_preview && (
                <span className="font-mono text-[11px] text-[#1D7A4C] shrink-0 max-w-[220px] truncate" title={activeProfile.static_proxy_preview}>
                  {activeProfile.static_proxy_preview}
                </span>
              )}
            </label>
            <input
              type="password"
              placeholder={
                activeProfile.static_proxy_preview
                  ? "留空保持当前 Keychain 节点/代理凭据不变，或粘贴新链接覆盖"
                  : "例如: vless://... · trojan://... · ss://... · 203.0.113.10:1080:user:pass"
              }
              value={proxySpecInput}
              onChange={(e) => {
                setProxySpecInput(e.target.value);
                if (e.target.value.trim()) {
                  setProxyEnabled(true);
                  setKillSwitch(true);
                }
              }}
              className="w-full rounded-xl bg-white border border-[#DFDDD6] px-3 py-2 text-[13px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
            />
          </div>

          <div className="flex flex-wrap items-center gap-2.5 pt-1">
            <button
              type="button"
              onClick={handleSaveProxy}
              className="inline-flex items-center gap-1.5 rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-4 py-2 text-[13px] font-medium transition cursor-pointer"
            >
              <Save className="w-3.5 h-3.5" />
              保存独立代理配置
            </button>
            <button
              type="button"
              onClick={handleProbeProxy}
              disabled={probing}
              className="inline-flex items-center gap-1.5 rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#1F1E1D] px-4 py-2 text-[13px] font-medium transition cursor-pointer disabled:opacity-50"
            >
              <Activity className="w-3.5 h-3.5 text-[#1D7A4C]" />
              {probing ? "正在测速…" : "一键测速与出口自检"}
            </button>
          </div>

          {/* Collapsible Subscription / Clash YAML / Multi-Node Importer */}
          <div className="rounded-xl border border-[#E6E4DD] bg-white overflow-hidden">
            <button
              type="button"
              onClick={() => setShowSubImporter((v) => !v)}
              className="w-full flex items-center justify-between px-3.5 py-2.5 text-[12px] font-medium text-[#3D3A36] hover:bg-[#FAF9F6] transition cursor-pointer"
            >
              <span className="inline-flex items-center gap-2">
                <Link2 className="w-3.5 h-3.5 text-[#D97757]" />
                从订阅链接 / Clash YAML / 多条节点导入挑节点
                {subNodes.length > 0 && (
                  <span className="rounded-full bg-[#FDF3EF] border border-[#F2CFC2] px-2 py-0.5 text-[10px] font-medium text-[#B85435]">
                    已载入 {subNodes.length} 个节点
                  </span>
                )}
              </span>
              {showSubImporter ? (
                <ChevronDown className="w-4 h-4 text-[#8E8A82]" />
              ) : (
                <ChevronRight className="w-4 h-4 text-[#8E8A82]" />
              )}
            </button>

            {showSubImporter && (
              <div className="px-3.5 pb-3.5 pt-2.5 border-t border-[#EFECE6] space-y-2.5">
                <div className="text-[11px] text-[#6B6862]">
                  一次拉取成功后节点列表将持久保存在本机，所有虚拟机均可一键挑选切换（无需反复拉取；更新失败时也会保留原节点列表）。各虚拟机独立走各自的代理实例与网络栈，100% 隔离。
                </div>
                {subUrlPreview && (
                  <div className="rounded-lg bg-[#FAF9F6] border border-[#ECEAE3] px-3 py-1.5 flex flex-wrap items-center justify-between gap-2 text-[11px] text-[#57544F]">
                    <span className="font-mono truncate flex-1" title={subUrlPreview}>
                      已存订阅：{subUrlPreview}
                    </span>
                    {subUpdatedAtMs && (
                      <span className="text-[#8E8A82] shrink-0">
                        上次更新 {new Date(subUpdatedAtMs).toLocaleString("zh-CN", { month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" })}
                      </span>
                    )}
                  </div>
                )}
                <textarea
                  rows={2}
                  value={subInput}
                  onChange={(e) => setSubInput(e.target.value)}
                  placeholder={
                    subHasSavedUrl
                      ? "已有保存的订阅链接（直接点下方「更新订阅」即可刷新），或粘贴新订阅 URL / Clash YAML 覆盖"
                      : "粘贴订阅 URL (https://...)、Clash YAML (proxies:)、Base64 订阅内容，或多行节点链接"
                  }
                  className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[12px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757] resize-y"
                />
                <div className="flex items-center gap-2">
                  <span className="text-[11px] text-[#6B6862] shrink-0">
                    拉取代理（可选）：
                  </span>
                  <input
                    value={subFetchProxy}
                    onChange={(e) => {
                      const val = e.target.value;
                      setSubFetchProxy(val);
                      try {
                        localStorage.setItem("claudaddy.sub_fetch_proxy", val);
                      } catch {}
                    }}
                    placeholder="留空自动探测系统代理 / Clash 配置 / 7897·7890·10808·10809 等，或填 http://127.0.0.1:10809"
                    className="flex-1 rounded-lg bg-[#FAF9F6] border border-[#DFDDD6] px-2.5 py-1 text-[11.5px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                  />
                </div>
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <button
                      type="button"
                      disabled={subLoading || !subInput.trim()}
                      onClick={() => void handleParseSubscription(false)}
                      className="inline-flex items-center gap-1.5 rounded-lg bg-[#1F1E1D] hover:bg-[#33312E] disabled:opacity-45 text-white px-3 py-1.5 text-[12px] font-medium transition cursor-pointer"
                    >
                      <RefreshCw
                        className={`w-3.5 h-3.5 ${subLoading ? "animate-spin" : ""}`}
                      />
                      {subLoading ? "正在解析…" : "解析并保存"}
                    </button>
                    {subHasSavedUrl && (
                      <button
                        type="button"
                        disabled={subLoading}
                        onClick={() => void handleParseSubscription(true)}
                        className="inline-flex items-center gap-1.5 rounded-lg border border-[#D97757] bg-[#FFF8F5] hover:bg-[#FDF0EA] disabled:opacity-45 text-[#B85435] px-3 py-1.5 text-[12px] font-medium transition cursor-pointer"
                      >
                        <RefreshCw
                          className={`w-3.5 h-3.5 ${subLoading ? "animate-spin" : ""}`}
                        />
                        更新订阅
                      </button>
                    )}
                    {subNodes.length > 0 && (
                      <button
                        type="button"
                        onClick={() => void handleClearSubscription()}
                        className="rounded-lg border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#6B6862] px-2.5 py-1.5 text-[11px] cursor-pointer"
                      >
                        清空订阅
                      </button>
                    )}
                  </div>
                  <span className="text-[10px] text-[#8E8A82]">
                    订阅链接存钥匙串，节点目录仅宿主机本地保存（不进 VM）
                  </span>
                </div>

                {subNodes.length > 0 && (
                  <div className="pt-2 border-t border-[#F0EFEA] space-y-2">
                    {activeProfile.static_proxy_enabled && activeProfile.static_proxy_preview && (
                      <div className="rounded-lg border border-[#F2CFC2] bg-[#FFFBF9] px-3 py-1.5 flex items-center justify-between gap-2 text-[11.5px]">
                        <div className="min-w-0 flex items-center gap-1.5">
                          <span className="shrink-0 font-medium text-[#B85435]">当前选中：</span>
                          <span
                            className="font-mono text-[#1F1E1D] truncate"
                            title={activeProfile.static_proxy_preview}
                          >
                            {activeProfile.static_proxy_preview}
                          </span>
                        </div>
                        {(probeResult?.exit_ip ?? activeProfile.last_exit_ip) && (
                          <span className="shrink-0 font-mono text-[11px] text-[#57544F]">
                            {probeResult?.exit_ip ?? activeProfile.last_exit_ip}
                          </span>
                        )}
                      </div>
                    )}
                    <div className="flex items-center gap-2">
                      <div className="relative flex-1">
                        <Search className="w-3.5 h-3.5 text-[#8E8A82] absolute left-2.5 top-1/2 -translate-y-1/2 pointer-events-none" />
                        <input
                          value={subSearch}
                          onChange={(e) =>
                            setSubSearch(e.target.value)
                          }
                          placeholder="搜索节点名称、地区或协议（如 美国、日本、VLESS）"
                          className="w-full rounded-lg bg-[#FAF9F6] border border-[#DFDDD6] pl-8 pr-3 py-1.5 text-[12px] text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                        />
                      </div>
                      <span className="text-[11px] font-mono text-[#8E8A82] shrink-0">
                        {filteredSubNodes.length} / {subNodes.length}
                      </span>
                    </div>

                    <div className="max-h-52 overflow-y-auto divide-y divide-[#F2F0EA] rounded-xl border border-[#ECEAE3] bg-[#FAF9F6]">
                      {filteredSubNodes.length === 0 ? (
                        <div className="px-3 py-4 text-center text-[12px] text-[#8E8A82]">
                          没有匹配的节点
                        </div>
                      ) : (
                        filteredSubNodes.map((node, idx) => {
                          const busy =
                            applyingNodeUri === node.raw_uri;
                          const isCurrent =
                            activeProfile.static_proxy_enabled &&
                            Boolean(activeProfile.static_proxy_preview) &&
                            activeProfile.static_proxy_preview === node.redacted_preview;
                          return (
                            <div
                              key={`${node.raw_uri}-${idx}`}
                              className={`flex items-center justify-between gap-2.5 px-3 py-2 transition ${isCurrent ? "bg-[#FFF8F5]" : "hover:bg-white"}`}
                            >
                              <div className="min-w-0 flex-1">
                                <div className="flex items-center gap-1.5">
                                  <span className="inline-flex items-center rounded bg-[#EFECE6] px-1.5 py-0.5 text-[10px] font-mono font-semibold text-[#57544F] shrink-0">
                                    {node.protocol}
                                  </span>
                                  <span
                                    className="text-[12px] font-medium text-[#1F1E1D] truncate"
                                    title={node.name}
                                  >
                                    {node.name}
                                  </span>
                                  {isCurrent && (
                                    <span className="inline-flex items-center gap-0.5 rounded-full bg-[#EDF7F0] border border-[#CBEAD5] px-1.5 py-0.5 text-[9.5px] font-medium text-[#1D7A4C] shrink-0">
                                      <Check className="w-2.5 h-2.5 stroke-[2.8]" />
                                      当前
                                    </span>
                                  )}
                                </div>
                                <div className="text-[10px] font-mono text-[#8E8A82] truncate mt-0.5">
                                  {node.server}:{node.port}
                                </div>
                              </div>
                              <button
                                type="button"
                                disabled={Boolean(applyingNodeUri)}
                                onClick={() =>
                                  handleApplySubscriptionNode(node)
                                }
                                className={`shrink-0 rounded-lg disabled:opacity-50 px-2.5 py-1 text-[11px] font-medium transition cursor-pointer ${isCurrent
                                  ? "border border-[#D97757] bg-white text-[#D97757] hover:bg-[#FFF5F1]"
                                  : "bg-[#D97757] hover:bg-[#C76545] text-white"
                                }`}
                              >
                                {busy ? "切换中…" : isCurrent ? "重新应用" : "选用并保存"}
                              </button>
                            </div>
                          );
                        })
                      )}
                    </div>
                  </div>
                )}
              </div>
            )}
          </div>
        </div>

        {/* Mode 2: Host Direct Network (2-Step Confirmation) */}
        <div className="rounded-xl border border-[#F2D59B] bg-[#FFFBF2] p-4 space-y-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <div className="text-[13px] font-medium text-[#1F1E1D]">
                备选：使用本机网络直连（需两次确认）
              </div>
              <div className="text-[11px] text-[#8A5A00] mt-0.5">
                没有独立住宅/服务器 IP 时，可放通虚拟机直接复用本机网络（自动兼容本机直连、macOS 系统代理与 TUN/VPN），修改后立即热生效。
              </div>
            </div>
            {!activeProfile.static_proxy_enabled &&
              !activeProfile.kill_switch ? (
              <span className="inline-flex items-center gap-1 rounded-full bg-[#EDF7F0] border border-[#CBEAD5] px-2.5 py-1 text-[11px] font-medium text-[#1D7A4C] shrink-0">
                <Check className="w-3 h-3" />
                当前已启用本机直连
              </span>
            ) : (
              <button
                type="button"
                onClick={() =>
                  setDirectNetStep((s) => (s === 0 ? 1 : s))
                }
                className="rounded-xl border border-[#E5C687] bg-white hover:bg-[#FFF5DF] text-[#8A5A00] px-3 py-1.5 text-xs font-medium cursor-pointer shrink-0"
              >
                切换为本机网络直连
              </button>
            )}
          </div>

          {directNetStep > 0 && (
            <div className="pt-2 border-t border-[#F2E0B6] flex flex-wrap items-center justify-between gap-2 text-[12px]">
              <span className="text-[#8A5A00]">
                {directNetStep === 1
                  ? "第 1 步确认：开启后本虚拟机将不再强制独立住宅 IP 隔离，而是复用宿主机网络。"
                  : "第 2 步最终确认：确认立即切换为「本机网络直连」并放通当前虚拟机联网？"}
              </span>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={async () => {
                    if (directNetStep < 2) {
                      setDirectNetStep(2);
                      return;
                    }
                    await handleConfirmDirectNetwork();
                  }}
                  className="rounded-lg bg-[#D97757] hover:bg-[#C76545] text-white px-3 py-1 font-medium cursor-pointer"
                >
                  {directNetStep === 1
                    ? "确认使用本机网络（1/2）"
                    : "再次确认并立即生效（2/2）"}
                </button>
                <button
                  type="button"
                  onClick={() => setDirectNetStep(0)}
                  className="rounded-lg border border-[#DFDDD6] bg-white px-2.5 py-1 text-[#57544F] cursor-pointer"
                >
                  取消
                </button>
              </div>
            </div>
          )}
        </div>

        {/* Local Health Lamp */}
        <div className="rounded-xl border border-[#ECEAE3] bg-white p-4 space-y-3">
          <div className="flex items-center justify-between">
            <span className="text-[13px] font-medium text-[#1F1E1D]">
              纯本地出口健康灯（零遥测）
            </span>
            <span
              className={`text-xs font-mono ${probeResult
                  ? probeResult.ok
                    ? "text-[#1D7A4C]"
                    : "text-[#C93B2B]"
                  : "text-[#8E8A82]"
                }`}
            >
              {probeResult
                ? probeResult.ok
                  ? `正常 · ${probeResult.latency_ms}ms`
                  : "异常"
                : "待测速"}
            </span>
          </div>

          <div className="grid grid-cols-2 gap-3 text-[12px] font-mono text-[#3D3A36]">
            <div>
              出口 IP：
              {probeResult?.exit_ip ??
                activeProfile.last_exit_ip ??
                "—"}
            </div>
            <div>
              国家/地区：
              {probeResult?.country
                ? `${probeResult.country} (${probeResult.country_code ?? ""})`
                : activeProfile.last_country_code ?? "—"}
            </div>
            <div>
              出口时区：
              {probeResult?.timezone ??
                activeProfile.last_timezone ??
                "—"}
            </div>
            <div>
              当前指纹时区：
              <span className="text-[#D97757]">
                {activeProfile.fingerprint.timezone}
              </span>
            </div>
            <div>
              IP 类型：
              {(probeResult?.is_isp ?? activeProfile.last_ip_is_isp) === true ? (
                <span className="text-[#1D7A4C] font-sans font-medium">住宅 / ISP IP</span>
              ) : (probeResult?.is_isp ?? activeProfile.last_ip_is_isp) === false ? (
                <span className="text-[#9A6700] font-sans font-medium">服务器 / 机房 IP</span>
              ) : (
                "—"
              )}
            </div>
            <div className="truncate" title={probeResult?.isp ?? probeResult?.org ?? activeProfile.last_ip_isp ?? ""}>
              运营商：{probeResult?.isp ?? probeResult?.org ?? activeProfile.last_ip_isp ?? "—"}
            </div>
          </div>

          {probeResult?.error && (
            <div className="rounded-lg bg-[#FDF2F2] border border-[#F5C6C6] px-3 py-2 text-xs font-mono text-[#B42318] break-all">
              {probeResult.error}
            </div>
          )}

          {(probeResult?.timezone ||
            activeProfile.last_timezone) && (
              <div className="pt-3 border-t border-[#F0EFEA] space-y-2.5">
                <div className="flex items-center gap-2">
                  <span className="text-[11px] text-[#6B6862] shrink-0">
                    拉取代理（可选）：
                  </span>
                  <input
                    value={subFetchProxy}
                    onChange={(e) => {
                      const val = e.target.value;
                      setSubFetchProxy(val);
                      try {
                        localStorage.setItem("claudaddy.sub_fetch_proxy", val);
                      } catch {}
                    }}
                    placeholder="留空自动探测系统代理 / Clash 配置 / 7897·7890·10808·10809 等，或填 http://127.0.0.1:10809"
                    className="flex-1 rounded-lg bg-[#FAF9F6] border border-[#DFDDD6] px-2.5 py-1 text-[11.5px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
                  />
                </div>
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <label className="inline-flex items-center gap-1.5 text-[12px] text-[#57544F] cursor-pointer">
                    <input
                      type="checkbox"
                      checked={syncUpstreamOnRegion}
                      onChange={(e) =>
                        setSyncUpstreamOnRegion(e.target.checked)
                      }
                      className="rounded accent-[#D97757]"
                    />
                    同时同步发给 Claude 的语言
                  </label>
                  <button
                    type="button"
                    onClick={handleApplyProbeRegion}
                    className="inline-flex items-center gap-1.5 rounded-xl bg-[#FAF9F6] hover:bg-[#EFECE6] border border-[#DFDDD6] text-[#1F1E1D] px-3 py-1.5 text-[12px] font-medium cursor-pointer"
                  >
                    <Fingerprint className="w-3.5 h-3.5 text-[#D97757]" />
                    按测速出口套用推荐指纹
                  </button>
                </div>

                {pendingUtc8 && pendingUtc8.applyDirectly && (
                  <div className="rounded-xl bg-[#FFF8EB] border border-[#F2D59B] p-3 flex flex-wrap items-center justify-between gap-2 text-[12px]">
                    <span className="text-[#8A5A00]">
                      检测到出口为 UTC+8（{pendingUtc8.label}
                      ），切换需两次确认：
                    </span>
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        onClick={handleConfirmUtc8Step}
                        className="rounded-lg bg-[#D97757] hover:bg-[#C76545] text-white px-3 py-1 font-medium cursor-pointer"
                      >
                        {tzStep === 1
                          ? "确认切换至 UTC+8（1/2）"
                          : "再次确认生效（2/2）"}
                      </button>
                      <button
                        type="button"
                        onClick={() => {
                          setPendingUtc8(null);
                          setTzStep(0);
                        }}
                        className="rounded-lg border border-[#DFDDD6] bg-white px-2.5 py-1 text-[#57544F] cursor-pointer"
                      >
                        取消
                      </button>
                    </div>
                  </div>
                )}
              </div>
            )}
        </div>
      </>
    )}
  </>);
}
