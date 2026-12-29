import { type ITheme } from "@xterm/xterm";

export type TerminalTarget = "host" | "vm";

export interface TerminalPaneProps {
  mountsPendingRestart?: boolean;
  profileId: string;
  profileName: string;
  workingDir: string | null;
  sharedDirs: string[];
  vmRunning: boolean;
  baseImageReady: boolean;
  bundledAvailable: boolean;
  installingAll: boolean;
  installProgressText: string | null;
  target: TerminalTarget;
  lightTheme: boolean;
  fingerprintTimezone: string;
  staticProxyEnabled: boolean;
  killSwitch: boolean;
  launchNonce: number;
  onStartVm: () => Promise<boolean>;
  onOneClickSetupAndStart: () => Promise<boolean>;
  onConfirmDirectNetwork: () => Promise<void>;
  onSelectDir: (dir: string) => void;
  onPickDir: () => Promise<void>;
  onOpenSettings: () => void;
  onOpenNetworkSettings: () => void;
  onSwitchTarget: (target: TerminalTarget) => void;
  onNotify: (msg: string, isError?: boolean) => void;
}

export interface PtyOutputEvent {
  attachment?: string;
  session_id: string;
  data: string;
}

export interface PtyExitEvent {
  session_id: string;
}

export interface VmConsoleOutputEvent {
  attachment?: string;
  profile_id: string;
  data: string;
}

export const LIGHT_XTERM_THEME: ITheme = {
  background: "#ffffff",
  foreground: "#1f1e1d",
  cursor: "#d97757",
  cursorAccent: "#ffffff",
  selectionBackground: "rgba(217, 119, 87, 0.22)",
  black: "#1f1e1d",
  red: "#c93b2b",
  green: "#1d7a4c",
  yellow: "#9a6700",
  blue: "#2563eb",
  magenta: "#7c3aed",
  cyan: "#0e7490",
  white: "#e6e4dd",
  brightBlack: "#73706a",
  brightRed: "#dc2626",
  brightGreen: "#16a34a",
  brightYellow: "#ca8a04",
  brightBlue: "#3b82f6",
  brightMagenta: "#9333ea",
  brightCyan: "#0891b2",
  brightWhite: "#faf9f5",
};

export const DARK_XTERM_THEME: ITheme = {
  background: "#181716",
  foreground: "#eceae4",
  cursor: "#d97757",
  cursorAccent: "#181716",
  selectionBackground: "rgba(217, 119, 87, 0.30)",
  black: "#262523",
  red: "#f87171",
  green: "#4ade80",
  yellow: "#fbbf24",
  blue: "#60a5fa",
  magenta: "#c084fc",
  cyan: "#22d3ee",
  white: "#eceae4",
  brightBlack: "#78716c",
  brightRed: "#fca5a5",
  brightGreen: "#86efac",
  brightYellow: "#fde047",
  brightBlue: "#93c5fd",
  brightMagenta: "#d8b4fe",
  brightCyan: "#67e8f9",
  brightWhite: "#ffffff",
};

export function PixelMascot() {
  return (
    <svg
      width="34"
      height="24"
      viewBox="0 0 34 24"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
    >
      <rect x="4" y="2" width="26" height="15" rx="1.5" fill="#D97757" />
      <rect x="0.5" y="7.5" width="4" height="5" rx="1" fill="#D97757" />
      <rect x="29.5" y="7.5" width="4" height="5" rx="1" fill="#D97757" />
      <rect x="6" y="17" width="3.5" height="6" rx="0.8" fill="#D97757" />
      <rect x="11" y="17" width="3.5" height="6" rx="0.8" fill="#D97757" />
      <rect x="19.5" y="17" width="3.5" height="6" rx="0.8" fill="#D97757" />
      <rect x="24.5" y="17" width="3.5" height="6" rx="0.8" fill="#D97757" />
      <rect x="8.5" y="6.5" width="3" height="4" rx="0.6" fill="#1F1E1D" />
      <rect x="22.5" y="6.5" width="3" height="4" rx="0.6" fill="#1F1E1D" />
    </svg>
  );
}

