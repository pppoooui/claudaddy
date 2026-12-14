import {useEffect,useRef,useState} from "react";
import {invoke} from "@tauri-apps/api/core";

interface Display extends EventTarget {
  scaleViewport:boolean; resizeSession:boolean; disconnect():void;
  clipboardPasteFrom(text:string):void;
  sendKey(key:number,code:string,down?:boolean):void;
}
export function GuestDesktop({query}:{query:URLSearchParams}){
  const profileId=query.get("profile");
  const screen=useRef<HTMLDivElement>(null);
  const display=useRef<Display|null>(null);
  const [status,setStatus]=useState("正在准备访客桌面，首次安装可能需要几分钟…");
  const [draft,setDraft]=useState("");
  const [copied,setCopied]=useState("");
  const [result,setResult]=useState("");
  const [busy,setBusy]=useState(false);
  const [ready,setReady]=useState(false);
  useEffect(()=>{
    let closed=false;
    async function connect(){
      // @ts-expect-error noVNC does not ship TypeScript declarations.
      const {default:RFB}=await import("@novnc/novnc");
      if(closed)return;
      const [url,folder]=await invoke<[string,string]>("guest_display",{profileId,project:query.get("project")});
      if(closed)return;
      const client:Display=new RFB(screen.current,url);
      display.current=client;
      client.scaleViewport=true;
      client.resizeSession=true;
      client.addEventListener("connect",()=>{if(closed)return;setReady(true);setStatus(folder)});
      client.addEventListener("disconnect",()=>{if(closed)return;setReady(false);setStatus("显示连接已断开，请关闭窗口后重开。")});
      client.addEventListener("clipboard",e=>{if(closed)return;setCopied((e as CustomEvent).detail.text)});
    }
    connect().catch(e=>{if(!closed)setStatus(String(e))});
    return ()=>{closed=true;display.current?.disconnect();display.current=null};
  },[profileId,query]);
  async function translate(reply:boolean){
    setBusy(true);
    try{
      const text=await invoke<string>("translate_code_draft",{profileId,text:reply?copied:draft,reply});
      if(reply)setResult(text);else setDraft(text);
    }catch(e){setResult(String(e))}
    finally{setBusy(false)}
  }
  return <main className="h-screen flex flex-col bg-neutral-50">
    <header className="px-4 py-2 text-xs break-words">{status}</header>
    <div ref={screen} className="flex-1 min-h-0"/>
    {ready&&<details><summary className="px-4 py-1 text-xs cursor-pointer">翻译</summary><div className="flex items-center gap-3 p-3 text-sm">
      <textarea className="flex-1 rounded-lg border border-neutral-300 bg-white p-2" placeholder="在这里用 Mac 输入法写草稿" disabled={busy} value={draft} onChange={e=>setDraft(e.target.value)}/>
      <button disabled={busy||!draft} onClick={()=>translate(false)}>{busy?"翻译中…":"翻译草稿"}</button>
      <button disabled={busy||!draft} onClick={()=>{display.current?.clipboardPasteFrom(draft);setResult("请在官方输入框按 Ctrl+V，核对后发送。")}}>复制到 VM</button>
      <button disabled={busy||!copied} title="先在访客内选中回复并按 Ctrl+C" onClick={()=>translate(true)}>翻译已复制回复</button>
    </div></details>}
    {result&&<div className="px-4 pb-3 max-h-48 overflow-auto whitespace-pre-wrap select-text text-sm"><button className="float-right" onClick={()=>setResult("")}>关闭</button>{result}</div>}
  </main>
}
