import {
  Globe,
  Search,
  ShieldCheck,
  Sparkles
} from "lucide-react";

export interface VmBrowserModalProps {
  profileId: string;
  profileName: string;
  exitIp: string | null;
  fingerprintTimezone?: string;
  initialViewportWidth?: number;
  initialViewportHeight?: number;
  initialUrl?: string | null;
  oauthMode?: boolean;
  onSubmitAuthCode?: (code: string) => Promise<void>;
  vmRunning: boolean;
  onClose: () => void;
  onStartVm: () => Promise<boolean>;
  onNotify: (msg: string, isError?: boolean) => void;
}

export interface CdpTargetTab {
  id: string;
  title: string;
  url: string;
  type: string;
}

export interface FramePayload {
  profile_id: string;
  data_base64: string;
  width: number;
  height: number;
}

export interface MetaPayload {
  profile_id: string;
  url: string;
  connected: boolean;
  error: string | null;
  loading?: boolean | null;
  tabs_changed?: boolean;
  new_target_id?: string | null;
}

export interface BookmarkItem {
  title: string;
  url: string;
  builtin?: boolean;
}

export interface ContextMenuState {
  clientX: number;
  clientY: number;
  linkUrl: string | null;
  selectedText: string;
}

export const DEFAULT_BOOKMARKS: BookmarkItem[] = [
  { title: "Claude", url: "https://claude.ai", builtin: true },
  {
    title: "Anthropic Console",
    url: "https://console.anthropic.com",
    builtin: true,
  },
  {
    title: "Claude IP 检测",
    url: "https://ip.net.coffee/claude/",
    builtin: true,
  },
  { title: "ipwho.is", url: "https://ipwho.is", builtin: true },
  { title: "Google", url: "https://www.google.com", builtin: true },
];

export function extractHost(url: string): string {
  try {
    return new URL(url).hostname.replace(/^www\./, "");
  } catch {
    return "";
  }
}

export function formatTabTitle(tab: CdpTargetTab): string {
  const title = tab.title?.trim();
  if (title && title !== "about:blank") return title;
  const host = extractHost(tab.url || "");
  if (host) return host;
  return "新标签页";
}

export function SiteIcon({ url, className = "w-3.5 h-3.5" }: { url: string; className?: string }) {
  const host = extractHost(url).toLowerCase();
  if (host.includes("claude.ai") || host.includes("anthropic.com")) {
    return <Sparkles className={`${className} text-[#D97757]`} />;
  }
  if (host.includes("ip.net.coffee") || host.includes("ipwho.is")) {
    return <ShieldCheck className={`${className} text-[#188038]`} />;
  }
  if (host.includes("google.")) {
    return <Search className={`${className} text-[#1A73E8]`} />;
  }
  return <Globe className={`${className} text-[#5F6368]`} />;
}

export function loadSavedBookmarks(profileId: string): BookmarkItem[] {
  try {
    const raw = localStorage.getItem(`claudaddy_bookmarks_${profileId}`);
    if (!raw) return DEFAULT_BOOKMARKS;
    const parsed = JSON.parse(raw) as BookmarkItem[];
    if (Array.isArray(parsed) && parsed.length > 0) return parsed;
  } catch {
    // Fallback to defaults
  }
  return DEFAULT_BOOKMARKS;
}

