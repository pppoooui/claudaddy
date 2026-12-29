import { useEffect, useState } from "react";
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

const COMMON_UPSTREAM_LANGUAGES = [
  "English",
  "Japanese",
  "Korean",
  "French",
  "German",
  "Spanish",
  "Portuguese",
  "Russian",
  "Arabic",
  "Hindi",
] as const;

const MORE_UPSTREAM_LANGUAGES = [
  "Chinese",
  "Italian",
  "Dutch",
  "Turkish",
  "Polish",
  "Swedish",
  "Norwegian",
  "Danish",
  "Finnish",
  "Greek",
  "Czech",
  "Romanian",
  "Hungarian",
  "Ukrainian",
  "Hebrew",
  "Thai",
  "Vietnamese",
  "Indonesian",
  "Malay",
  "Filipino",
  "Bengali",
  "Urdu",
  "Persian",
  "Swahili",
  "Tamil",
  "Telugu",
] as const;

const UPSTREAM_LANGUAGE_LABELS: Record<string, string> = {
  English: "英语 (English)",
  Japanese: "日语 (Japanese)",
  Korean: "韩语 (Korean)",
  French: "法语 (French)",
  German: "德语 (German)",
  Spanish: "西班牙语 (Spanish)",
  Portuguese: "葡萄牙语 (Portuguese)",
  Russian: "俄语 (Russian)",
  Arabic: "阿拉伯语 (Arabic)",
  Hindi: "印地语 (Hindi)",
  Chinese: "中文 (Chinese)",
  Italian: "意大利语 (Italian)",
  Dutch: "荷兰语 (Dutch)",
  Turkish: "土耳其语 (Turkish)",
  Polish: "波兰语 (Polish)",
  Swedish: "瑞典语 (Swedish)",
  Norwegian: "挪威语 (Norwegian)",
  Danish: "丹麦语 (Danish)",
  Finnish: "芬兰语 (Finnish)",
  Greek: "希腊语 (Greek)",
  Czech: "捷克语 (Czech)",
  Romanian: "罗马尼亚语 (Romanian)",
  Hungarian: "匈牙利语 (Hungarian)",
  Ukrainian: "乌克兰语 (Ukrainian)",
  Hebrew: "希伯来语 (Hebrew)",
  Thai: "泰语 (Thai)",
  Vietnamese: "越南语 (Vietnamese)",
  Indonesian: "印尼语 (Indonesian)",
  Malay: "马来语 (Malay)",
  Filipino: "菲律宾语 (Filipino)",
  Bengali: "孟加拉语 (Bengali)",
  Urdu: "乌尔都语 (Urdu)",
  Persian: "波斯语 (Persian)",
  Swahili: "斯瓦希里语 (Swahili)",
  Tamil: "泰米尔语 (Tamil)",
  Telugu: "泰卢固语 (Telugu)",
};

const ALL_UPSTREAM_LANGUAGES: string[] = [
  ...COMMON_UPSTREAM_LANGUAGES,
  ...MORE_UPSTREAM_LANGUAGES,
];

const isCommonUpstreamLanguage = (language: string) =>
  (COMMON_UPSTREAM_LANGUAGES as readonly string[]).includes(language);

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
  const [showMoreLanguages, setShowMoreLanguages] = useState(
    () => !isCommonUpstreamLanguage(upstreamLang),
  );
  useEffect(() => {
    setShowMoreLanguages(!isCommonUpstreamLanguage(activeProfile.upstream_lang));
  }, [activeProfile.id]);
  const commonLanguageSelected = isCommonUpstreamLanguage(upstreamLang);
  const showExtendedLanguages = showMoreLanguages || !commonLanguageSelected;
  const customUpstreamLanguage =
    upstreamLang && !ALL_UPSTREAM_LANGUAGES.includes(upstreamLang)
      ? upstreamLang
      : null;

  return (<>
    {/* TAB 1: Translation */}
    {settingsTab === "translate" && (
      <>
        <p className="rounded-xl bg-[#f8f6f2] px-4 py-3 text-xs leading-5 text-[#645e56]">启用翻译后，待翻译的自然语言会发往所选翻译端点。程序会将可识别的代码、路径和网址替换为占位符，其他敏感内容仍可能随文本发送。</p>
        {!activeProfile.has_translator_key && otherTranslationSources.length > 0 && (
          <div className="rounded-xl border border-[#CBEAD5] bg-[#EDF7F0] px-4 py-3 flex flex-wrap items-center justify-between gap-2">
            <div className="text-[12px] text-[#1D7A4C]">
              <span className="font-medium">检测到其他虚拟机已配置翻译 API：</span>
              可一键复用（全部虚拟机共享同一 Key，各自保持独立 SQLite 缓存与代理端口）。
            </div>
            <button
              type="button"
              onClick={() => {
                const first = otherTranslationSources[0];
                const label = `#${first.vmNum} ${displayVmName(first.profile.name)}`;
                void handleReuseTranslationFrom(first.profile.id, label);
              }}
              className="inline-flex items-center gap-1.5 rounded-lg bg-[#1D7A4C] hover:bg-[#16653E] text-white px-3 py-1.5 text-[11.5px] font-medium transition cursor-pointer shrink-0"
            >
              <KeyRound className="w-3.5 h-3.5" />
              一键复用 #{otherTranslationSources[0].vmNum} {displayVmName(otherTranslationSources[0].profile.name)}
            </button>
          </div>
        )}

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
              翻译引擎（网络出口取决于代理配置）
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
              value={showExtendedLanguages ? "__more__" : upstreamLang}
              onChange={(e) => {
                const value = e.target.value;
                if (value === "__more__") {
                  setShowMoreLanguages(true);
                  return;
                }
                setShowMoreLanguages(false);
                setUpstreamLang(value);
              }}
              className="w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
            >
              {COMMON_UPSTREAM_LANGUAGES.map((language) => (
                <option key={language} value={language}>
                  {UPSTREAM_LANGUAGE_LABELS[language] ?? language}
                </option>
              ))}
              <option value="__more__">更多语言（共 36 种）…</option>
            </select>
            {showExtendedLanguages && (
              <select
                value={commonLanguageSelected ? "" : upstreamLang}
                onChange={(e) => {
                  const value = e.target.value;
                  if (!value) return;
                  setUpstreamLang(value);
                  setShowMoreLanguages(true);
                }}
                className="mt-1.5 w-full rounded-xl bg-[#FAF9F6] border border-[#DFDDD6] px-3 py-2 text-[13px] text-[#1F1E1D] focus:outline-none focus:border-[#D97757]"
              >
                <option value="" disabled>
                  选择更多语言…
                </option>
                {MORE_UPSTREAM_LANGUAGES.map((language) => (
                  <option key={language} value={language}>
                    {UPSTREAM_LANGUAGE_LABELS[language] ?? language}
                  </option>
                ))}
                {customUpstreamLanguage && (
                  <option value={customUpstreamLanguage}>
                    {customUpstreamLanguage}（当前）
                  </option>
                )}
              </select>
            )}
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
