import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { confirm, open, save } from "@tauri-apps/plugin-dialog";
import { displayVmName } from "./workspaceOptions";
import type { CliPrivacy, DiagnosticsExportResult, ProfileView, ProfileRuntimeStatus } from "./types";

type Notice = (text: string, error?: boolean) => void;
const card =
  "rounded-2xl border border-[#e7e4df] p-4 space-y-3 text-[13px] text-[#282724]";
const action =
  "rounded-lg border border-[#dedad4] bg-white px-3 py-1.5 text-xs hover:bg-[#f5f3ee] disabled:opacity-50";
const hint = "text-[12px] leading-5 text-[#706c65]";
const flags: [keyof CliPrivacy, string][] = [
  ["disable_telemetry", "关闭可选使用指标"],
  ["disable_error_reporting", "关闭错误上报"],
  ["disable_feedback_survey", "关闭反馈问卷"],
  ["disable_feedback_command", "关闭反馈命令"],
  ["disable_bug_command", "关闭旧版错误反馈命令"],
  ["disable_nonessential_traffic", "严格静默模式"],
];

export function MountWarning({
  profileId,
  notify,
  change,
  onRestarted,
  onBusy,
}: {
  change: ProfileRuntimeStatus["mount_change"];
  onRestarted?: () => Promise<unknown>;
  onBusy?: (busy: boolean) => void;
  profileId: string;
  notify: Notice;
}) {
  const [busy, setBusy] = useState(false);
  async function restart() {
    setBusy(true);
    onBusy?.(true);
    try {
      const restarted = await invoke<boolean>("restart_shared_vm", {
        profileId,
      });
      await onRestarted?.();
      notify(
        restarted
          ? "虚拟机已重新启动，请等待服务就绪"
          : "虚拟机已停止，下次启动将应用新权限",
      );
    } catch (e) {
      notify(String(e), true);
    } finally {
      onBusy?.(false);
      setBusy(false);
    }
  }
  return (
    <aside
      role="alert"
      className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-amber-300 bg-amber-50 p-3 text-xs leading-5 text-amber-950"
    >
      <p className="flex-1 min-w-56">
        <b>共享目录待重启</b> · {change === "added"
          ? "新增目录将在重启后挂载，现有目录可继续使用。"
          : change === "writable"
            ? "原只读目录将在重启后可写，新增挂载也会同时生效。"
            : "已撤销共享或收紧权限。虚拟机仍保留旧挂载，已有终端可保存工作，新会话需先重启。"}
        重启会中断任务，请先保存工作。
      </p>
      <button className={action} disabled={busy} onClick={() => void restart()}>
        {busy ? "重启中…" : "立即重启虚拟机"}
      </button>
    </aside>
  );
}

function GitRisk({ profileId, dir }: { profileId: string; dir: string }) {
  const [result, setResult] = useState("");
  useEffect(() => {
    let live = true;
    invoke<string>("check_project_git", { profileId, dirPath: dir })
      .then((text) => {
        if (live) setResult(text);
      })
      .catch(() => {
        if (live) setResult("未能安全检查 .git/config");
      });
    return () => {
      live = false;
    };
  }, [profileId, dir]);
  return (
    <p className={result.startsWith("发现") || result.startsWith("未能") ? "text-xs text-amber-800" : hint}>
      {result}
    </p>
  );
}

type Props = {
  agentStatus?: { available: boolean } | null;
  boot: { log_retention_days: number };
  loadBootstrap: () => Promise<unknown>;
  activeProfile: ProfileView;
  runtime?: ProfileRuntimeStatus | null;
  notify: Notice;
  updateProfileInState: (profile: ProfileView) => void;
  handleRemoveDir: (dir: string) => Promise<void>;
  refreshRuntime: (
    id: string,
    options?: { force?: boolean },
  ) => Promise<unknown>;
};

export function PrivacySettings({
  activeProfile: p,
  agentStatus,
  boot,
  loadBootstrap,
  runtime,
  notify,
  updateProfileInState,
  handleRemoveDir,
  refreshRuntime,
}: Props) {
  const profileId = p.id;
  const running =
    runtime?.profile_id === profileId && runtime.vm.state === "running";
  const [busy, setBusy] = useState(false);
  const [reports, setReports] = useState(false);
  const available = Boolean(agentStatus?.available);
  const [mcp, setMcp] = useState("尚未读取");
  const [changed, setChanged] = useState(false);
  useEffect(() => {
    if (!running) {
      setMcp("虚拟机未运行");
      return;
    }
    if (!available) {
      setMcp("等待 Agent 就绪");
      return;
    }
    let live = true;
    invoke<{ mcp_servers: { name: string; enabled: boolean }[] }>(
      "vm_agent_list_plugins",
      { profileId },
    )
      .then((data) => {
        if (!live) return;
        if (!Array.isArray(data?.mcp_servers)) {
          setMcp("未能读取 MCP 列表");
          return;
        }
        setMcp(
          data.mcp_servers
            .filter((s) => s?.enabled)
            .map((s) => s.name)
            .join("、") || "没有已启用的服务",
        );
      })
      .catch(() => {
        if (live) setMcp("暂时无法读取 MCP 列表");
      });
    return () => {
      live = false;
    };
  }, [profileId, running, available]);
  async function run(task: () => Promise<void>) {
    if (busy) return;
    setBusy(true);
    try {
      await task();
    } catch (e) {
      notify(String(e), true);
    } finally {
      setBusy(false);
    }
  }
  async function saveFlag(key: keyof CliPrivacy, value: boolean) {
    if (
      key === "disable_nonessential_traffic" &&
      value &&
      !(await confirm(
        "此模式会停用 CLI 自动更新与远程特性开关。仍需联网登录和调用模型。确认开启？",
        { kind: "warning" },
      ))
    )
      return;
    const privacy = { ...p.cli_privacy, [key]: value };
    updateProfileInState(
      await invoke<ProfileView>("set_cli_privacy", { profileId, privacy }),
    );
    setChanged(true);
  }
  async function share(dirPath: string, readOnly: boolean, existing: boolean) {
    if (
      !readOnly &&
      !(await confirm(
        "允许虚拟机修改此目录中的文件？启用 Apple Bridge 后，宿主机工具也可在此目录运行。",
      ))
    )
      return;
    updateProfileInState(
      await invoke<ProfileView>("add_project_dir", {
        profileId,
        dirPath,
        readOnly,
        existing,
      }),
    );
    await refreshRuntime(profileId, { force: true });
  }
  async function clean(command: string, message: string, dirPath?: string) {
    if (!(await confirm(message, { kind: "warning" }))) return;
    const n = await invoke<number>(command, { profileId, dirPath });
    notify("已清理 " + n + " 项");
    await refreshRuntime(profileId, { force: true });
  }
  async function exportLogs() {
    const destPath = await save({
      defaultPath: "claudaddy-diagnostics.tar.gz",
      filters: [{ name: "Compressed Archive", extensions: ["tar.gz"] }],
    });
    if (!destPath) return;
    const res = await invoke<DiagnosticsExportResult>("export_diagnostics_bundle", {
      destPath,
      includeMacosCrashReports: reports,
    });
    notify(`已导出本地脱敏诊断包（${(res.size_bytes / 1024).toFixed(1)} KB，含 ${res.included_files.length} 个文件），请核对后再分享`);
  }
  const endpoint = (() => {
    try {
      return new URL(p.translation_base_url).hostname;
    } catch {
      return "所选翻译服务";
    }
  })();
  const services = [
    ["Anthropic / 模型服务", "账户登录、额度、模型请求、会话上下文和工具结果"],
    [endpoint, "翻译开启时发送待翻译文本。占位符无法覆盖所有敏感内容"],
    ["ipwho.is", "探测出口 IP、运营商及地区，服务方可见出口地址"],
    ["GitHub Releases", "查询版本、下载更新与镜像资源"],
    ["clients2.google.com", "安装浏览器扩展时发送扩展 ID 与版本参数"],
    ["npm", "安装 CLI 或运行指定版本 MCP 时请求包名和版本"],
  ];
  return (
    <fieldset disabled={busy} className="space-y-4 min-w-0">
      <section className={card}>
        <h3 className="font-semibold">Claude Code 隐私 · {displayVmName(p.name)}</h3>
        <p className={hint}>
          按虚拟机保存。Guest Agent 和 VM 终端需重启虚拟机，Claudaddy
          启动的宿主机终端需新建会话。独立打开的终端不受管理。
        </p>
        <div className="grid grid-cols-1 lg:grid-cols-2 gap-3">
          {flags.map(([key, label]) => (
            <label key={key} className="flex gap-2 items-center">
              <input
                type="checkbox"
                className="accent-[#b65b40]"
                checked={p.cli_privacy[key]}
                onChange={(e) => {
                  const on = e.target.checked;
                  void run(() => saveFlag(key, on));
                }}
              />
              {label}
            </label>
          ))}
        </div>
        <p className="text-xs leading-5 text-amber-800">
          严格静默默认关闭。开启会停用 CLI
          自动更新与远程特性开关，可能影响其他选项。登录和模型调用仍需联网。
        </p>
        {changed && (
          <p role="status" className={hint}>
            设置已保存。重启虚拟机或新建宿主机终端后生效。
          </p>
        )}
      </section>
      <section className={card}>
        <div className="flex items-center justify-between">
          <h3 className="font-semibold">项目与工具权限</h3>
          <button
            className={action}
            onClick={() =>
              void run(async () => {
                const dir = await open({ directory: true, multiple: false });
                if (typeof dir === "string") await share(dir, true, false);
              })
            }
          >
            添加只读目录
          </button>
        </div>
        {running && runtime.mounts_pending_restart && (
          <MountWarning key={profileId} profileId={profileId} notify={notify}
            change={runtime.mount_change} onBusy={setBusy}
            onRestarted={() => refreshRuntime(profileId, { force: true })} />
        )}
        <p className={hint}>
          Apple Bridge{" "}
          {p.apple_bridge_enabled
            ? "已配置启用，可在读写目录调用宿主机工具"
            : "未启用"}
          。只读限制适用于 VM 挂载，宿主机终端仍拥有本机账户权限。
        </p>
        <p className="break-all text-xs">已启用的 MCP · {mcp}</p>
        {p.shared_dirs.length === 0 && <p className={hint}>尚未授权项目目录</p>}
        {p.shared_dirs.map((dir) => {
          const ro = p.read_only_dirs.includes(dir);
          return (
            <div
              key={dir}
              className="border-t border-[#edeae4] pt-3 space-y-1.5"
            >
              <p className="break-all select-text">{dir}</p>
              <GitRisk profileId={profileId} dir={dir} />
              <div className="flex flex-wrap gap-2">
                <select
                  aria-label={dir + " 的挂载权限"}
                  className={action}
                  value={ro ? "ro" : "rw"}
                  onChange={(e) => {
                    const next = e.target.value === "ro";
                    void run(() => share(dir, next, true));
                  }}
                >
                  <option value="rw">读写</option>
                  <option value="ro">只读</option>
                </select>
                {!ro && (
                  <button
                    className={action}
                    onClick={() =>
                      void run(() =>
                        clean(
                          "clear_project_attachments",
                          "清理该项目 .claudaddy-attachments 中由应用暂存的附件？历史消息可能失去引用。",
                          dir,
                        ),
                      )
                    }
                  >
                    清理附件
                  </button>
                )}
                <button
                  className={action}
                  onClick={() =>
                    void run(async () => {
                      await handleRemoveDir(dir);
                    })
                  }
                >
                  撤销共享
                </button>
              </div>
            </div>
          );
        })}
        <p className={hint}>
          只读检查项目 .git/config。建议把 .claudaddy-attachments/ 加入
          .gitignore，提交前检查附件是否已被跟踪。
        </p>
      </section>
      <section className={card}>
        <h3 className="font-semibold">外部服务与数据流向</h3>
        {services.map(([name, detail]) => (
          <div key={name} className="grid grid-cols-[35%_1fr] gap-3 text-xs">
            <span className="break-all">{name}</span>
            <span className={hint}>{detail}</span>
          </div>
        ))}
        <p className={hint}>
          Claudaddy
          不采集键鼠活动统计，不将按键或鼠标事件写入日志。输入内容可能作为命令、消息或表单由目标应用处理和保存。
        </p>
      </section>
      <section className={card}>
        <h3 className="font-semibold">本地数据与诊断</h3>
        <p className={hint}>
          <label>
            全部配置的日志保留期{" "}
            <select
              className={action}
              value={boot.log_retention_days}
              onChange={(e) => {
                const days = Number(e.target.value);
                void run(async () => {
                  await invoke("set_log_retention_days", { days });
                  await loadBootstrap();
                  notify("下次启动时按新期限清理日志");
                });
              }}
            >
              {[7, 14, 30].map((d) => (
                <option key={d} value={d}>
                  {d} 天{d === 14 ? "（默认）" : ""}
                </option>
              ))}
            </select>
          </label>
          <br />
          启动时按修改时间清理过期的应用及 VM 日志。手动清理不删除 macOS
          系统报告。分享前请复核脱敏结果。
        </p>
        <label className="flex gap-2">
          <input
            type="checkbox"
            checked={reports}
            onChange={(e) => setReports(e.target.checked)}
          />
          导出时包含 macOS 崩溃报告（可能包含硬件及系统构建信息）
        </label>
        <div className="flex flex-wrap gap-2">
          <button className={action} onClick={() => void run(exportLogs)}>
            导出诊断包
          </button>
          <button
            className={action}
            onClick={() =>
              void run(() =>
                clean(
                  "clear_diagnostics_logs",
                  "清空本机所有配置的应用与 VM 日志？",
                ),
              )
            }
          >
            清空本地日志
          </button>
          <button
            className={action}
            onClick={() =>
              void run(() =>
                clean(
                  "clear_translation_cache",
                  "清空当前配置的翻译与对话还原缓存？历史双语对话的原文还原可能受影响。",
                ),
              )
            }
          >
            清空当前翻译缓存
          </button>
        </div>
      </section>
    </fieldset>
  );
}
