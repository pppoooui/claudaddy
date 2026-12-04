import {
  KeyRound,
  RefreshCw,
  Save
} from "lucide-react";
import { LightMetric } from "./LightMetric";
import type {
  BootstrapState,
  ProfileView,
  TranslationMode,
  TranslationProviderKind
} from "./types";
import type { WorkspaceState } from "./useWorkspaceState";
import { MODE_LABELS, displayVmName } from "./workspaceOptions";

type Props = Pick<WorkspaceState,
  "runtime" | "settingsTab" | "transProvider" | "setTransProvider"
  | "transBaseUrl" | "setTransBaseUrl" | "transModel" | "setTransModel"
  | "upstreamLang" | "setUpstreamLang" | "transLang" | "setTransLang"
  | "transKeyInput" | "setTransKeyInput" | "syncingTransKeys"
> & {
  boot: BootstrapState;
  activeProfile: ProfileView;
  handleHotSwitchMode: (mode: TranslationMode) => Promise<void>;
  handleSaveTranslation: () => Promise<void>;
  handleReuseTranslationFrom: (srcProfileId: string, srcLabel: string) => Promise<void>;
  handleSyncTranslationToOthers: (onlyMissing: boolean) => Promise<void>;
  otherTranslationSources: { profile: ProfileView; vmNum: number; }[];
  otherMissingTransCount: number;
};

export function TranslationSettings({ boot, runtime, settingsTab, transProvider, setTransProvider, transBaseUrl, setTransBaseUrl,
  transModel, setTransModel, upstreamLang, setUpstreamLang, transLang, setTransLang, transKeyInput,
  setTransKeyInput, syncingTransKeys, activeProfile, handleHotSwitchMode, handleSaveTranslation,
  handleReuseTranslationFrom, handleSyncTranslationToOthers, otherTranslationSources, otherMissingTransCount, }: Props) {
  return (<>
    {/* TAB 1: Translation */}
    {settingsTab === "translate" && (
      <>
        <div className="flex items-center justify-between rounded-xl bg-[#FAF9F6] border border-[#ECEAE3] p-4">
          <div>
            <div className="text-[13px] font-medium text-[#1F1E1D]">
              实时翻译模式（热切换）
            </div>
            <div className="text-[11px] text-[#8E8A82] mt-0.5">
              代码块、命令、tool_use 与 thinking 零延迟原样透传
            </div>
          </div>
          <div className="inline-flex rounded-xl bg-[#ECEAE3] p-0.5">
            {(["zh_only", "bilingual", "off"] as TranslationMode[]).map(
              (mode) => (
                <button
                  key={mode}
                  type="button"
                  onClick={() => handleHotSwitchMode(mode)}
                  className={`px-3 py-1 rounded-lg text-xs font-medium transition cursor-pointer ${activeProfile.translation_mode === mode
                      ? "bg-white text-[#1F1E1D] shadow-2xs"
                      : "text-[#6B6862] hover:text-[#1F1E1D]"
                    }`}
                >
                  {MODE_LABELS[mode]}
                </button>
              ),
            )}
          </div>
        </div>

        <div className="grid grid-cols-2 gap-4">
          <div>
            <label className="block text-[12px] text-[#57544F] mb-1.5">
              翻译引擎（宿主机直连，不耗静态 IP）
            </label>
            <select
              value={transProvider}
              onChange={(e) => {
                const val = e.target
                  .value as TranslationProviderKind;
                setTransProvider(val);
                if (val === "deepseek") {
                  setTransBaseUrl("https://api.deepseek.com/v1");
                  setTransModel("deepseek-chat");
                }
              }}
              className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
            >
              <option value="deepseek">DeepSeek（默认推荐）</option>
              <option value="open_ai_compatible">
                自定义 OpenAI 兼容
              </option>
            </select>
          </div>
          <div>
            <label className="block text-[12px] text-[#57544F] mb-1.5">
              模型名称 (Model)
            </label>
            <input
              value={transModel}
              onChange={(e) => setTransModel(e.target.value)}
              className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
            />
          </div>
          <div>
            <label className="block text-[12px] text-[#57544F] mb-1.5">
              发给 Claude 的语言
            </label>
            <select
              value={upstreamLang}
              onChange={(e) => setUpstreamLang(e.target.value)}
              className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
            >
              <option value="English">英语 (English)</option>
              <option value="Japanese">日语 (Japanese)</option>
              <option value="Korean">韩语 (Korean)</option>
            </select>
          </div>
          <div>
            <label className="block text-[12px] text-[#57544F] mb-1.5">
              回复显示语言
            </label>
            <input
              value={transLang}
              onChange={(e) => setTransLang(e.target.value)}
              className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
            />
          </div>
          <div>
            <label className="block text-[12px] text-[#57544F] mb-1.5">
              API Base URL
            </label>
            <input
              value={transBaseUrl}
              onChange={(e) => setTransBaseUrl(e.target.value)}
              className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
            />
          </div>
          <div>
            <label className="flex items-center justify-between text-[12px] text-[#57544F] mb-1.5">
              <span className="inline-flex items-center gap-1">
                <KeyRound className="w-3.5 h-3.5 text-[#1D7A4C]" />
                API Key（存入钥匙串）
              </span>
              {activeProfile.translator_key_preview && (
                <span className="font-mono text-[11px] text-[#1D7A4C]">
                  已存 {activeProfile.translator_key_preview}
                </span>
              )}
            </label>
            <input
              type="password"
              placeholder={
                activeProfile.has_translator_key
                  ? "留空保持当前密钥不变"
                  : "sk-..."
              }
              value={transKeyInput}
              onChange={(e) => setTransKeyInput(e.target.value)}
              className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] font-mono text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
            />
          </div>
        </div>

        {otherTranslationSources.length > 0 && (
          <div className="rounded-xl bg-[#FAF9F6] border border-[#ECEAE3] px-3.5 py-2.5 flex flex-wrap items-center gap-2">
            <span className="text-[11px] text-[#6B6862] shrink-0">
              填入历史记录（一键复用已有 Key）：
            </span>
            {otherTranslationSources.map(({ profile: src, vmNum }) => {
              const srcLabel = `#${vmNum} ${displayVmName(src.name)}`;
              return (
                <button
                  key={src.id}
                  type="button"
                  onClick={() =>
                    handleReuseTranslationFrom(src.id, srcLabel)
                  }
                  className="inline-flex items-center gap-1.5 rounded-lg border border-[#DFDDD6] bg-white hover:border-[#D97757] hover:bg-[#FDF3EF] px-2.5 py-1 text-[11px] text-[#3D3A36] transition cursor-pointer"
                >
                  <KeyRound className="w-3 h-3 text-[#1D7A4C]" />
                  <span>{srcLabel}</span>
                  {src.translator_key_preview && (
                    <span className="font-mono text-[10px] text-[#8E8A82]">
                      ({src.translator_key_preview})
                    </span>
                  )}
                </button>
              );
            })}
          </div>
        )}

        <div className="grid grid-cols-4 gap-2.5 pt-1">
          <LightMetric
            label="代理状态"
            value={runtime?.proxy_running ? "运行中" : "已停止"}
          />
          <LightMetric
            label="API Key / OAuth"
            value={`${runtime?.metrics.api_key_requests ?? 0} / ${runtime?.metrics.oauth_requests ?? 0}`}
          />
          <LightMetric
            label="缓存条目 / 命中"
            value={`${runtime?.cache.translation_entries ?? 0} / ${runtime?.cache.total_hits ?? 0}`}
          />
          <LightMetric
            label="上下文无损还原"
            value={`${runtime?.metrics.roundtrip_restores ?? 0}`}
          />
        </div>

        <div className="flex flex-wrap items-center justify-between gap-2 pt-2">
          <div>
            {activeProfile.has_translator_key &&
              boot.profiles.length > 1 && (
                <button
                  type="button"
                  disabled={syncingTransKeys}
                  onClick={() =>
                    handleSyncTranslationToOthers(
                      otherMissingTransCount > 0,
                    )
                  }
                  className="inline-flex items-center gap-1.5 rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#3D3A36] px-3 py-2 text-[12px] font-medium transition cursor-pointer disabled:opacity-50"
                >
                  <RefreshCw
                    className={`w-3.5 h-3.5 text-[#D97757] ${syncingTransKeys ? "animate-spin" : ""}`}
                  />
                  {otherMissingTransCount > 0
                    ? `同步 Key 到其余 ${otherMissingTransCount} 台未配置虚拟机`
                    : "同步当前翻译配置到全部虚拟机"}
                </button>
              )}
          </div>
          <button
            type="button"
            onClick={handleSaveTranslation}
            className="inline-flex items-center gap-1.5 rounded-xl bg-[#D97757] hover:bg-[#C76545] text-white px-4 py-2 text-[13px] font-medium transition cursor-pointer"
          >
            <Save className="w-3.5 h-3.5" />
            保存翻译配置
          </button>
        </div>
      </>
    )}
  </>);
}
