import utcPlusEightZones from "../../../crates/claudaddy-core/src/profile/utc_plus_eight.json";
import type {
  TranslationMode
} from "./types";

export type SettingsTab = "translate" | "proxy" | "fingerprint" | "vm" | "privacy" | "system";

export const MODE_LABELS: Record<TranslationMode, string> = {
  zh_only: "纯中文",
  bilingual: "双语",
  off: "原文",
};

export const UTC_PLUS_EIGHT_TZS = new Set(utcPlusEightZones);

export function isUtcPlusEightTimezone(tz: string): boolean {
  return UTC_PLUS_EIGHT_TZS.has(tz.trim().toLowerCase());
}

export function displayVmName(name: string): string {
  return name === "Default Profile" ? "默认虚拟机" : name;
}

export function formatRamMb(mb: number): string {
  if (!Number.isFinite(mb) || mb < 0) return "—";
  if (mb >= 1024) return `${(mb / 1024).toFixed(1)}G`;
  return `${Math.round(mb)}M`;
}

function capToolDetail(text: string, max = 4000): string {
  return text.length > max ? `${text.slice(0, max)}\n…（已截断）` : text;
}

function countToolLines(value: unknown): number {
  if (typeof value !== "string" || value.length === 0) return 0;
  const normalized = value.replace(/\r\n/g, "\n").replace(/\n$/, "");
  return normalized ? normalized.split("\n").length : 0;
}

function countShellCommands(command: string): number {
  const parts = command
    .split(/\n|&&|\|\||;/)
    .map((part) => part.trim())
    .filter(Boolean);
  return Math.max(1, parts.length);
}

export function summarizeLiveTool(
  name: string,
  input: Record<string, unknown> | undefined,
): { label: string; detail: string; added: number; removed: number; activeText: string } {
  const inp = input ?? {};
  const fp = String(inp.file_path ?? inp.path ?? inp.notebook_path ?? "");
  const base = fp ? fp.split("/").filter(Boolean).pop() ?? fp : "";

  if (name === "Write") {
    const content = typeof inp.content === "string" ? inp.content : "";
    return {
      label: base ? `已建立 ${base}` : "已写入文件",
      detail: [
        fp ? `路径：${fp}` : "",
        content ? capToolDetail(content) : "",
      ].filter(Boolean).join("\n\n"),
      added: countToolLines(content),
      removed: 0,
      activeText: base ? `正在写入 ${base}…` : "正在写入文件…",
    };
  }
  if (name === "Edit") {
    const oldText = typeof inp.old_string === "string" ? inp.old_string : "";
    const newText = typeof inp.new_string === "string" ? inp.new_string : "";
    return {
      label: base ? `已编辑 ${base}` : "已编辑文件",
      detail: [
        fp ? `路径：${fp}` : "",
        oldText || newText
          ? `--- 原内容 ---\n${capToolDetail(oldText)}\n+++ 新内容 +++\n${capToolDetail(newText)}`
          : "",
      ].filter(Boolean).join("\n\n"),
      added: countToolLines(newText),
      removed: countToolLines(oldText),
      activeText: base ? `正在编辑 ${base}…` : "正在编辑文件…",
    };
  }
  if (name === "MultiEdit" && Array.isArray(inp.edits)) {
    let added = 0;
    let removed = 0;
    const diffs: string[] = [];
    for (const [index, rawEdit] of (inp.edits as Array<Record<string, unknown>>).entries()) {
      const oldText = typeof rawEdit?.old_string === "string" ? rawEdit.old_string : "";
      const newText = typeof rawEdit?.new_string === "string" ? rawEdit.new_string : "";
      added += countToolLines(newText);
      removed += countToolLines(oldText);
      if (oldText || newText) {
        diffs.push(`--- 修改 ${index + 1} · 原内容 ---\n${capToolDetail(oldText)}\n+++ 修改 ${index + 1} · 新内容 +++\n${capToolDetail(newText)}`);
      }
    }
    return {
      label: base ? `已编辑 ${base}` : "已批量编辑文件",
      detail: [fp ? `路径：${fp}` : "", ...diffs].filter(Boolean).join("\n\n"),
      added,
      removed,
      activeText: base ? `正在编辑 ${base}…` : "正在编辑文件…",
    };
  }
  if (name === "Bash") {
    const cmd = String(inp.command ?? "").trim();
    const desc = typeof inp.description === "string" ? inp.description : "";
    return {
      label: `已执行 ${countShellCommands(cmd)} 个指令`,
      detail: cmd ? capToolDetail(`$ ${cmd}`) : "",
      added: 0,
      removed: 0,
      activeText: desc ? `正在执行：${desc}…` : "正在执行指令…",
    };
  }
  if (name === "Read") {
    return {
      label: base ? `已读取 ${base}` : "已读取文件",
      detail: fp,
      added: 0,
      removed: 0,
      activeText: base ? `正在读取 ${base}…` : "正在读取文件…",
    };
  }
  if (name === "TodoWrite") {
    return {
      label: "已更新任务清单",
      detail: "",
      added: 0,
      removed: 0,
      activeText: "正在规划任务进度…",
    };
  }
  return {
    label: name.startsWith("mcp__") ? `已调用 ${name.slice(5)}` : `已调用 ${name}`,
    detail: capToolDetail(JSON.stringify(inp), 1200),
    added: 0,
    removed: 0,
    activeText: `正在调用 ${name}…`,
  };
}

export interface RegionPreset {
  id: string;
  label: string;
  countryCode: string;
  timezone: string;
  locale: string;
  acceptLanguage: string;
}

export const REGION_PRESETS: RegionPreset[] = [
  {
    id: "us-east",
    label: "美东 (纽约)",
    countryCode: "US",
    timezone: "America/New_York",
    locale: "en_US.UTF-8",
    acceptLanguage: "en-US,en;q=0.9",
  },
  {
    id: "us-central",
    label: "美中 (芝加哥)",
    countryCode: "US",
    timezone: "America/Chicago",
    locale: "en_US.UTF-8",
    acceptLanguage: "en-US,en;q=0.9",
  },
  {
    id: "us-west",
    label: "美西 (洛杉矶)",
    countryCode: "US",
    timezone: "America/Los_Angeles",
    locale: "en_US.UTF-8",
    acceptLanguage: "en-US,en;q=0.9",
  },
  {
    id: "jp",
    label: "日本 (东京)",
    countryCode: "JP",
    timezone: "Asia/Tokyo",
    locale: "ja_JP.UTF-8",
    acceptLanguage: "ja-JP,ja;q=0.9,en-US;q=0.8,en;q=0.7",
  },
  {
    id: "kr",
    label: "韩国 (首尔)",
    countryCode: "KR",
    timezone: "Asia/Seoul",
    locale: "ko_KR.UTF-8",
    acceptLanguage: "ko-KR,ko;q=0.9,en-US;q=0.8,en;q=0.7",
  },
  {
    id: "gb",
    label: "英国 (伦敦)",
    countryCode: "GB",
    timezone: "Europe/London",
    locale: "en_GB.UTF-8",
    acceptLanguage: "en-GB,en;q=0.9",
  },
  {
    id: "de",
    label: "德国 (柏林)",
    countryCode: "DE",
    timezone: "Europe/Berlin",
    locale: "de_DE.UTF-8",
    acceptLanguage: "de-DE,de;q=0.9,en-US;q=0.8,en;q=0.7",
  },
  {
    id: "sg",
    label: "新加坡 (UTC+8)",
    countryCode: "SG",
    timezone: "Asia/Singapore",
    locale: "en_SG.UTF-8",
    acceptLanguage: "en-SG,en;q=0.9",
  },
];

export interface TimezoneOption {
  timezone: string;
  label: string;
  countryCode: string;
  locale: string;
  acceptLanguage: string;
}

export const TIMEZONE_GROUPS: Array<{ group: string; options: TimezoneOption[] }> = [
  {
    group: "美国（按东西海岸时区细分）",
    options: [
      {
        timezone: "America/New_York",
        label: "美国东部 · 纽约 / 华盛顿 / 迈阿密 (UTC-5/-4)",
        countryCode: "US",
        locale: "en_US.UTF-8",
        acceptLanguage: "en-US,en;q=0.9",
      },
      {
        timezone: "America/Chicago",
        label: "美国中部 · 芝加哥 / 达拉斯 / 休斯顿 (UTC-6/-5)",
        countryCode: "US",
        locale: "en_US.UTF-8",
        acceptLanguage: "en-US,en;q=0.9",
      },
      {
        timezone: "America/Denver",
        label: "美国山地 · 丹佛 / 盐湖城 (UTC-7/-6)",
        countryCode: "US",
        locale: "en_US.UTF-8",
        acceptLanguage: "en-US,en;q=0.9",
      },
      {
        timezone: "America/Phoenix",
        label: "美国亚利桑那 · 凤凰城 (UTC-7 无夏令时)",
        countryCode: "US",
        locale: "en_US.UTF-8",
        acceptLanguage: "en-US,en;q=0.9",
      },
      {
        timezone: "America/Los_Angeles",
        label: "美国西部 · 洛杉矶 / 旧金山 / 西雅图 (UTC-8/-7)",
        countryCode: "US",
        locale: "en_US.UTF-8",
        acceptLanguage: "en-US,en;q=0.9",
      },
      {
        timezone: "America/Anchorage",
        label: "美国阿拉斯加 · 安克雷奇 (UTC-9/-8)",
        countryCode: "US",
        locale: "en_US.UTF-8",
        acceptLanguage: "en-US,en;q=0.9",
      },
      {
        timezone: "Pacific/Honolulu",
        label: "美国夏威夷 · 檀香山 (UTC-10)",
        countryCode: "US",
        locale: "en_US.UTF-8",
        acceptLanguage: "en-US,en;q=0.9",
      },
    ],
  },
  {
    group: "亚太地区",
    options: [
      {
        timezone: "Asia/Tokyo",
        label: "日本 · 东京 / 大阪 (UTC+9)",
        countryCode: "JP",
        locale: "ja_JP.UTF-8",
        acceptLanguage: "ja-JP,ja;q=0.9,en-US;q=0.8,en;q=0.7",
      },
      {
        timezone: "Asia/Seoul",
        label: "韩国 · 首尔 (UTC+9)",
        countryCode: "KR",
        locale: "ko_KR.UTF-8",
        acceptLanguage: "ko-KR,ko;q=0.9,en-US;q=0.8,en;q=0.7",
      },
      {
        timezone: "Australia/Sydney",
        label: "澳大利亚 · 悉尼 / 墨尔本 (UTC+10/+11)",
        countryCode: "AU",
        locale: "en_AU.UTF-8",
        acceptLanguage: "en-AU,en;q=0.9,en-US;q=0.8",
      },
      {
        timezone: "Asia/Singapore",
        label: "新加坡 (UTC+8 · 需两次确认)",
        countryCode: "SG",
        locale: "en_SG.UTF-8",
        acceptLanguage: "en-SG,en;q=0.9,en-US;q=0.8",
      },
    ],
  },
  {
    group: "欧洲与加拿大",
    options: [
      {
        timezone: "Europe/London",
        label: "英国 · 伦敦 (UTC+0/+1)",
        countryCode: "GB",
        locale: "en_GB.UTF-8",
        acceptLanguage: "en-GB,en;q=0.9,en-US;q=0.8",
      },
      {
        timezone: "Europe/Berlin",
        label: "德国 · 柏林 / 法兰克福 (UTC+1/+2)",
        countryCode: "DE",
        locale: "de_DE.UTF-8",
        acceptLanguage: "de-DE,de;q=0.9,en-US;q=0.8,en;q=0.7",
      },
      {
        timezone: "Europe/Paris",
        label: "法国 · 巴黎 (UTC+1/+2)",
        countryCode: "FR",
        locale: "fr_FR.UTF-8",
        acceptLanguage: "fr-FR,fr;q=0.9,en-US;q=0.8,en;q=0.7",
      },
      {
        timezone: "Europe/Amsterdam",
        label: "荷兰 · 阿姆斯特丹 (UTC+1/+2)",
        countryCode: "NL",
        locale: "nl_NL.UTF-8",
        acceptLanguage: "nl-NL,nl;q=0.9,en-US;q=0.8,en;q=0.7",
      },
      {
        timezone: "America/Toronto",
        label: "加拿大东部 · 多伦多 (UTC-5/-4)",
        countryCode: "CA",
        locale: "en_CA.UTF-8",
        acceptLanguage: "en-CA,en;q=0.9,en-US;q=0.8",
      },
      {
        timezone: "America/Vancouver",
        label: "加拿大西部 · 温哥华 (UTC-8/-7)",
        countryCode: "CA",
        locale: "en_CA.UTF-8",
        acceptLanguage: "en-CA,en;q=0.9,en-US;q=0.8",
      },
    ],
  },
];

export const ALL_TIMEZONE_OPTIONS: TimezoneOption[] = TIMEZONE_GROUPS.flatMap(
  (g) => g.options,
);

export const VIEWPORT_PRESETS: Array<{ label: string; w: number; h: number }> = [
  { label: "1440×900", w: 1440, h: 900 },
  { label: "1512×982", w: 1512, h: 982 },
  { label: "1920×1080", w: 1920, h: 1080 },
  { label: "1366×768", w: 1366, h: 768 },
];

export interface PendingUtc8Target {
  label: string;
  timezone: string;
  locale?: string;
  acceptLanguage?: string;
  countryCode?: string;
  applyDirectly?: boolean;
}

