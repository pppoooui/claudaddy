import {useState} from "react";
import {invoke} from "@tauri-apps/api/core";
import {listen} from "@tauri-apps/api/event";
import type {ProfileView} from "./types";

export function OfficialCode({p}:{p:ProfileView}) {
  const [selected,select]=useState("");
  const [busy,setBusy]=useState(false);
  const [message,show]=useState("");
  const [binding,bind]=useState("");
  const mounts=p.project_mounts;
  const folder=mounts.find(m=>m.guest_path===selected)?.guest_path ?? mounts[0]?.guest_path;
  async function open() {
    setBusy(true);
    show("等待 SSH，首次安装可能需要几分钟…");
    try {
      const host=await invoke<string>("official_code",{profileId:p.id,folder});
      show(`确认 root@${host} 和 ${folder}。⌘ 点击会话可独立开窗。`);
    } catch(e){show(String(e))}
    finally{setBusy(false)}
  }
  async function attach(){
    bind("请立即切到此 VM 的官方独立窗口，保持前台直到绑定。");
    let off, offError;
    try {
      off=await listen<string>("code-bound",e=>{
        if(e.payload===p.id)bind("已绑定 · ⌘⌥T 翻译并填回。关闭窗口解除。");
      });
      offError=await listen<string>("code-translation-failed",e=>{
        if(e.payload===p.id)show("翻译失败，未提交。请检查翻译服务、凭据和受保护文本。");
      });
      await invoke("official_translation",{profileId:p.id});
    } catch(e){show(String(e))}
    finally{off?.();offError?.();bind("")}
  }
  return <div onClick={e=>e.stopPropagation()} className="text-xs space-y-1 break-all">
    <select aria-label="官方 Code 项目" className="w-full" disabled={busy} value={folder??""} onChange={e=>select(e.target.value)}>
      {!folder&&<option>请先授权项目目录</option>}
      {mounts.map(m=><option key={m.guest_path} title={m.host_path}>{m.guest_path}</option>)}
    </select>
    <button className="text-[#B85435] disabled:opacity-50" disabled={!folder||busy} onClick={open}>打开官方 Code</button>
    <details><summary>发送前翻译（实验）</summary>
      仅绑定此 VM 专用窗口，勿切换会话。鼠标点击已识别的发送按钮会翻译后提交。回车或未识别的按钮会直接发送。命令和复杂路径请用反引号包围。提示音表示操作未完成，请检查草稿。建议先用 ⌘⌥T 核对。
      <button disabled={!!binding} onClick={attach}>{binding||"绑定窗口并启用"}</button>
    </details>
    <div role="status">{message}</div>
  </div>
}
