import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { save as saveDialog } from "@tauri-apps/plugin-dialog";
import {
  CheckCircle2,
  Download,
  ExternalLink,
  FileArchive,
  FolderOpen,
  RefreshCw,
  RotateCcw,
  ShieldCheck,
  AlertTriangle
} from "lucide-react";
import { useEffect, useState } from "react";
import type {
  DiagnosticsExportResult,
  DiagnosticsOverview,
  UpdateCheckResult,
  UpdateDownloadProgress,
  UpdateInstallResult
} from "./types";

interface Props {
  active: boolean;
  appVersion: string;
  autoAction: "check_for_updates" | null;
  onConsumeAutoAction: () => void;
  notify: (msg: string, isError?: boolean) => void;
}

function formatBytes(bytes: number | null | undefined): string {
  if (!bytes || bytes <= 0) return "0 B";
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${bytes} B`;
}

function isSafeGithubReleaseUrl(raw: string): boolean {
  try {
    const parsed = new URL(raw);
    return (
      parsed.protocol === "https:" &&
      (parsed.hostname === "github.com" || parsed.hostname.endsWith(".github.com"))
    );
  } catch {
    return false;
  }
}

export function SystemSettings({
  active,
  appVersion,
  autoAction,
  onConsumeAutoAction,
  notify,
}: Props) {
  const [checking, setChecking] = useState(false);
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckResult | null>(null);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [installing, setInstalling] = useState(false);
  const [downloadProg, setDownloadProg] = useState<UpdateDownloadProgress | null>(null);
  const [installResult, setInstallResult] = useState<UpdateInstallResult | null>(null);

  const [diagOverview, setDiagOverview] = useState<DiagnosticsOverview | null>(null);
  const [includeReports, setIncludeReports] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [lastExport, setLastExport] = useState<DiagnosticsExportResult | null>(null);

  const loadDiagnostics = async () => {
    try {
      const ov = await invoke<DiagnosticsOverview>("get_diagnostics_overview");
      setDiagOverview(ov);
    } catch {
      // Non-fatal
    }
  };

  const handleCheckUpdates = async () => {
    setChecking(true);
    setUpdateError(null);
    try {
      const res = await invoke<UpdateCheckResult>("check_for_updates", {
        manifestUrl: null,
      });
      setUpdateInfo(res);
      notify(res.message);
    } catch (err) {
      const msg = String(err);
      setUpdateError(msg);
      notify(`检查更新失败: ${msg}`, true);
    } finally {
      setChecking(false);
    }
  };

  const handleInstallUpdate = async () => {
    setInstalling(true);
    setDownloadProg(null);
    setUpdateError(null);
    try {
      const res = await invoke<UpdateInstallResult>("install_signed_update", {
        manifestUrl: updateInfo?.manifest_source ?? null,
      });
      setInstallResult(res);
      notify(res.message);
    } catch (err) {
      const msg = String(err);
      setUpdateError(msg);
      notify(`安装更新失败: ${msg}`, true);
    } finally {
      setInstalling(false);
    }
  };

  const handleExportDiagnostics = async () => {
    setExporting(true);
    try {
      const picked = await saveDialog({
        title: "导出脱敏本地诊断与崩溃日志包",
        defaultPath: `claudaddy-diagnostics-v${appVersion}.tar.gz`,
        filters: [{ name: "Compressed Archive", extensions: ["tar.gz"] }],
      });
      if (!picked) {
        setExporting(false);
        return;
      }
      const res = await invoke<DiagnosticsExportResult>("export_diagnostics_bundle", {
        destPath: picked,
        includeMacosCrashReports: includeReports,
      });
      setLastExport(res);
      await loadDiagnostics();
      notify(`已导出本地脱敏诊断包（${formatBytes(res.size_bytes)}，含 ${res.included_files.length} 个文件）`);
    } catch (err) {
      notify(`导出诊断包失败: ${String(err)}`, true);
    } finally {
      setExporting(false);
    }
  };

  useEffect(() => {
    if (!active) return;
    void loadDiagnostics();
  }, [active]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void listen<UpdateDownloadProgress>("update-download-progress", (ev) => {
      if (disposed) return;
      setDownloadProg(ev.payload);
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    if (!active || !autoAction) return;
    onConsumeAutoAction();
    if (autoAction === "check_for_updates") {
      void handleCheckUpdates();
    }
  }, [active, autoAction]);

  if (!active) return null;

  const pct =
    downloadProg && downloadProg.total_bytes > 0
      ? Math.min(100, Math.round((downloadProg.downloaded_bytes / downloadProg.total_bytes) * 100))
      : 0;

  return (
    <div className="space-y-4">
      {/* Card 1: Signed Manifest + Incremental Auto-Updater */}
      <div className="rounded-xl bg-[#FAF9F6] border border-[#ECEAE3] p-4 space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <div className="flex items-center gap-2 text-[13.5px] font-medium text-[#1F1E1D]">
              <ShieldCheck className="w-4 h-4 text-[#1D7A4C]" />
              自动更新（Ed25519 签名清单 + 增量复用镜像）
            </div>
            <div className="text-[11.5px] text-[#6B6862] mt-0.5">
              当前版本 <span className="font-mono font-medium text-[#1F1E1D]">v{appVersion}</span> · 仅安装通过内置 Ed25519 公钥与 macOS 代码签名双重校验的增量更新包，复用本地 546MB 离线镜像。
            </div>
          </div>
          <button
            type="button"
            disabled={checking || installing}
            onClick={() => void handleCheckUpdates()}
            className="inline-flex items-center gap-1.5 rounded-xl bg-[#1F1E1D] hover:bg-[#33312E] disabled:opacity-50 text-white px-3.5 py-2 text-[12px] font-medium transition cursor-pointer shrink-0"
          >
            <RefreshCw className={`w-3.5 h-3.5 ${checking ? "animate-spin" : ""}`} />
            {checking ? "正在检查…" : "检查更新"}
          </button>
        </div>

        {updateInfo && (
          <div className="rounded-xl border border-[#E6E4DD] bg-white p-3.5 space-y-2.5 text-[12px]">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                {updateInfo.signature_verified ? (
                  <span className="inline-flex items-center gap-1 rounded-full bg-[#EDF7F0] border border-[#CBEAD5] px-2 py-0.5 text-[11px] font-medium text-[#1D7A4C]">
                    <CheckCircle2 className="w-3 h-3" />
                    Ed25519 签名已校验
                  </span>
                ) : (
                  <span className="inline-flex items-center gap-1 rounded-full bg-[#FFF8EB] border border-[#F2D59B] px-2 py-0.5 text-[11px] font-medium text-[#9A6700]">
                    <AlertTriangle className="w-3 h-3" />
                    无签名清单（仅查询）
                  </span>
                )}
                <span className="font-mono font-medium text-[#1F1E1D]">
                  v{updateInfo.current_version} → v{updateInfo.latest_version}
                </span>
              </div>
              <span className="text-[11px] text-[#8E8A82]">
                {updateInfo.incremental_mode}
                {updateInfo.download_size_bytes ? ` · ${formatBytes(updateInfo.download_size_bytes)}` : ""}
              </span>
            </div>

            <div className="text-[#3D3A36] leading-relaxed">{updateInfo.message}</div>

            {updateInfo.notes && (
              <pre className="max-h-36 overflow-y-auto whitespace-pre-wrap rounded-lg bg-[#FAF9F6] border border-[#EFECE6] p-2.5 text-[11px] text-[#57544F] font-sans">
                {updateInfo.notes.slice(0, 1500)}
              </pre>
            )}

            <div className="flex flex-wrap items-center gap-2 pt-1">
              {updateInfo.can_auto_install && !installResult && (
                <button
                  type="button"
                  disabled={installing}
                  onClick={() => void handleInstallUpdate()}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-[#D97757] hover:bg-[#C76545] disabled:opacity-50 text-white px-3.5 py-1.5 text-[12px] font-medium transition cursor-pointer"
                >
                  <Download className="w-3.5 h-3.5" />
                  {installing ? "正在增量安装…" : "立即下载并增量安装"}
                </button>
              )}
              {installResult?.relaunch_required && (
                <button
                  type="button"
                  onClick={() => void invoke("relaunch_app")}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-[#1D7A4C] hover:bg-[#16653E] text-white px-3.5 py-1.5 text-[12px] font-medium transition cursor-pointer"
                >
                  <RotateCcw className="w-3.5 h-3.5" />
                  立即重启生效
                </button>
              )}
              {isSafeGithubReleaseUrl(updateInfo.release_url) && (
                <button
                  type="button"
                  onClick={() => {
                    if (!isSafeGithubReleaseUrl(updateInfo.release_url)) {
                      notify("更新链接地址无效，已拦截打开", true);
                      return;
                    }
                    void invoke("open_external_url", { url: updateInfo.release_url }).catch(
                      (err) => notify(`打开链接失败: ${String(err)}`, true),
                    );
                  }}
                  className="inline-flex items-center gap-1 rounded-xl border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#3D3A36] px-3 py-1.5 text-[11.5px] font-medium transition cursor-pointer"
                >
                  <ExternalLink className="w-3 h-3" />
                  查看 GitHub Releases
                </button>
              )}
            </div>
          </div>
        )}

        {installing && downloadProg && (
          <div className="rounded-xl border border-[#E6E4DD] bg-white p-3 space-y-1.5">
            <div className="flex items-center justify-between text-[11.5px] text-[#57544F]">
              <span>
                {downloadProg.stage === "verifying"
                  ? "正在校验 SHA-256 与 macOS 代码签名并复用离线镜像…"
                  : "正在下载签名增量更新包…"}
              </span>
              <span className="font-mono tabular-nums">
                {formatBytes(downloadProg.downloaded_bytes)} / {formatBytes(downloadProg.total_bytes)} ({pct}%)
              </span>
            </div>
            <div className="h-1.5 w-full rounded-full bg-[#EFECE6] overflow-hidden">
              <div
                className="h-full rounded-full bg-[#D97757] transition-all"
                style={{ width: `${pct}%` }}
              />
            </div>
          </div>
        )}

        {updateError && (
          <div className="rounded-lg bg-[#FDF2F2] border border-[#F5C6C6] px-3 py-2 text-[11.5px] font-mono text-[#B42318] break-all">
            {updateError}
          </div>
        )}
      </div>

      {/* Card 2: Zero-Telemetry Local Crash Logs & Diagnostics Export */}
      <div className="rounded-xl bg-[#FAF9F6] border border-[#ECEAE3] p-4 space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <div className="flex items-center gap-2 text-[13.5px] font-medium text-[#1F1E1D]">
              <FileArchive className="w-4 h-4 text-[#D97757]" />
              本地崩溃日志与诊断导出
            </div>
            <div className="text-[11.5px] text-[#6B6862] mt-0.5">
              诊断包仅导出到本机。会尝试遮盖凭据、邮箱和用户路径，请在分享前复核。
              <label className="mt-2 flex gap-2"><input type="checkbox" checked={includeReports} onChange={e=>setIncludeReports(e.target.checked)}/>包含 macOS 崩溃报告（可能含硬件与系统构建信息）</label>
            </div>
          </div>
          <button
            type="button"
            disabled={exporting}
            onClick={() => void handleExportDiagnostics()}
            className="inline-flex items-center gap-1.5 rounded-xl bg-[#D97757] hover:bg-[#C76545] disabled:opacity-50 text-white px-3.5 py-2 text-[12px] font-medium transition cursor-pointer shrink-0"
          >
            <FileArchive className="w-3.5 h-3.5" />
            {exporting ? "正在打包…" : "导出本地诊断包 (.tar.gz)"}
          </button>
        </div>

        <div className="grid grid-cols-3 gap-2.5 text-[12px]">
          <div className="rounded-xl border border-[#E6E4DD] bg-white px-3 py-2">
            <div className="text-[11px] text-[#8E8A82]">崩溃记录</div>
            <div className="font-mono font-medium text-[#1F1E1D] mt-0.5">
              {diagOverview?.crash_count ?? 0} 份
            </div>
          </div>
          <div className="rounded-xl border border-[#E6E4DD] bg-white px-3 py-2">
            <div className="text-[11px] text-[#8E8A82]">前端异常日志</div>
            <div className="font-mono font-medium text-[#1F1E1D] mt-0.5">
              {diagOverview?.frontend_error_lines ?? 0} 条
            </div>
          </div>
          <div className="rounded-xl border border-[#E6E4DD] bg-white px-3 py-2">
            <div className="text-[11px] text-[#8E8A82]">本地日志体积</div>
            <div className="font-mono font-medium text-[#1F1E1D] mt-0.5">
              {formatBytes(diagOverview?.total_log_bytes)}
            </div>
          </div>
        </div>

        {diagOverview && diagOverview.recent_crashes.length > 0 && (
          <div className="rounded-xl border border-[#E6E4DD] bg-white divide-y divide-[#F2F0EA] max-h-36 overflow-y-auto">
            {diagOverview.recent_crashes.map((c) => (
              <div
                key={`${c.source}-${c.file_name}`}
                className="px-3 py-1.5 flex items-center justify-between gap-2 text-[11.5px]"
              >
                <span className="font-mono text-[#3D3A36] truncate">{c.file_name}</span>
                <span className="text-[#8E8A82] shrink-0 font-mono">
                  {c.source === "macos" ? "macOS 崩溃" : "Rust Panic"} · {formatBytes(c.size_bytes)}
                </span>
              </div>
            ))}
          </div>
        )}

        {diagOverview?.log_dir && (
          <div className="flex flex-wrap items-center justify-between gap-2 pt-1 text-[11px] text-[#8E8A82]">
            <span className="font-mono truncate flex-1" title={diagOverview.log_dir}>
              日志目录：{diagOverview.log_dir}
            </span>
            <button
              type="button"
              onClick={() => void invoke("reveal_in_finder", { path: diagOverview.log_dir })}
              className="inline-flex items-center gap-1 rounded-lg border border-[#DFDDD6] bg-white hover:bg-[#F5F4F0] text-[#3D3A36] px-2.5 py-1 text-[11px] cursor-pointer shrink-0"
            >
              <FolderOpen className="w-3 h-3" />
              在访达中打开
            </button>
          </div>
        )}

        {lastExport && (
          <div className="rounded-xl border border-[#CBEAD5] bg-[#EDF7F0] px-3 py-2 flex flex-wrap items-center justify-between gap-2 text-[11.5px] text-[#1D7A4C]">
            <span className="font-mono truncate flex-1" title={lastExport.output_path}>
              已导出：{lastExport.output_path}（{formatBytes(lastExport.size_bytes)}）
            </span>
            <button
              type="button"
              onClick={() => void invoke("reveal_in_finder", { path: lastExport.output_path })}
              className="inline-flex items-center gap-1 rounded-lg bg-white border border-[#CBEAD5] px-2.5 py-1 text-[11px] font-medium text-[#1D7A4C] hover:bg-[#F5FBF7] cursor-pointer shrink-0"
            >
              <FolderOpen className="w-3 h-3" />
              在访达中显示
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
