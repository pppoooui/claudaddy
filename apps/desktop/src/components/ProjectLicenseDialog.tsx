import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";

export function ProjectLicenseDialog({ profileId, hostDir, close }: {
  profileId: string;
  hostDir: string;
  close: (created: boolean) => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [holder, setHolder] = useState("");
  const [yearInput, setYearInput] = useState(String(new Date().getFullYear()));
  const [confirmed, setConfirmed] = useState(false);
  const [preview, setPreview] = useState("");
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const parsedYear = /^\d{4}$/.test(yearInput.trim()) ? Number.parseInt(yearInput.trim(), 10) : NaN;
  const yearValid = Number.isInteger(parsedYear) && parsedYear >= 1900 && parsedYear <= 9999;
  useEffect(() => {
    const element = dialog.current!;
    element.showModal();
    return () => element.close();
  }, []);
  useEffect(() => {
    let active = true;
    setConfirmed(false);
    setPreview("");
    setError("");
    if (holder.trim() && yearValid) {
      invoke<string>("preview_mitnc", { holder, year: parsedYear })
        .then(text => { if (active) setPreview(text); })
        .catch(err => { if (active) setError(String(err)); });
    } else if (holder.trim() && yearInput.trim()) {
      setError("请输入 1900 至 9999 之间的四位整数年份");
    }
    return () => { active = false; };
  }, [holder, yearInput, parsedYear, yearValid]);
  async function create() {
    if (!preview || !confirmed || !yearValid || saving) return;
    setSaving(true);
    try {
      await invoke("add_project_mitnc", { profileId, hostDir, holder, year: parsedYear, confirmed });
      close(true);
    } catch (err) {
      setError(String(err));
      setSaving(false);
    }
  }
  return <dialog ref={dialog} className="m-auto max-h-[90vh] w-[520px] max-w-[94vw] rounded-2xl bg-white p-6 text-sm text-[#252522] shadow-xl backdrop:bg-black/25"
    aria-label="为项目添加 MITNC-1.0" onCancel={e => { e.preventDefault(); if (!saving) close(false); }}>
    <h2 className="mb-2 text-lg font-semibold">添加 MITNC-1.0 许可</h2>
    <p className="mb-3 break-all rounded-lg bg-[#f5f5f3] px-3 py-2 font-mono text-xs">{hostDir}/LICENSE</p>
    <p className="mb-4 text-[13px] leading-5 text-[#62625d]">第 2 条排除 Anthropic 及指定关联方，并要求再分发时保留限制。许可声明不会阻止工具读取文件。已有许可文件将保留。</p>
    <div className="flex gap-3">
      <label className="flex-1">版权人<input autoFocus value={holder} maxLength={150} placeholder="姓名或组织全称" disabled={saving}
        onChange={e => setHolder(e.target.value)} className="mt-1 w-full rounded-lg border border-[#dededb] p-2"/></label>
      <label className="w-24">年份<input type="text" inputMode="numeric" pattern="[0-9]*" maxLength={4} value={yearInput} disabled={saving}
        onChange={e => setYearInput(e.target.value.replace(/[^\d]/g, "").slice(0, 4))} className="mt-1 w-full rounded-lg border border-[#dededb] p-2"/></label>
    </div>
    <pre className="my-4 max-h-[30vh] overflow-auto whitespace-pre-wrap rounded-lg border border-[#e6e6e3] p-3 text-xs leading-5">{preview || "填写版权人及年份后预览许可全文"}</pre>
    <label className="flex items-center gap-2 text-[13px]"><input type="checkbox" disabled={!preview || saving} checked={confirmed} onChange={e => setConfirmed(e.target.checked)}/>我有权为该项目采用此许可，并确认创建文件。</label>
    {error && <p role="alert" className="mt-2 text-red-700">{error}</p>}
    <div className="mt-5 flex justify-end gap-2">
      <button type="button" disabled={saving} onClick={() => close(false)} className="rounded-lg px-4 py-2 hover:bg-[#efefed]">取消</button>
      <button type="button" disabled={!preview || !confirmed || !yearValid || saving} onClick={() => void create()} className="rounded-lg bg-[#242420] px-4 py-2 text-white disabled:opacity-40">{saving ? "写入中…" : "创建 LICENSE"}</button>
    </div>
  </dialog>;
}
