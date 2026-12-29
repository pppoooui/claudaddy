// Optional local browser regression. Run from apps/desktop with playwright-core
// available via node_modules or NODE_PATH, and a local Chrome installation.
import { createRequire } from "node:module";
import { createServer } from "vite";
const { chromium } = createRequire(import.meta.url)("playwright-core");
import assert from "node:assert/strict";

import path from "node:path";

const body = `<html><head><meta charset="utf-8"></head><body><div id="root"></div><script type="module" src="/privacy-regression.tsx"></script></body></html>`;
const server = await createServer({
  server: { port: 0, host: "127.0.0.1" },
  plugins: [
    {
      name: "privacy-test",
      enforce: "pre",
      configureServer(s) {
        s.middlewares.use("/privacy-preview", async (_, res) => {
          res.setHeader("Content-Type", "text/html");
          res.end(await s.transformIndexHtml("/privacy-preview.html", body));
        });
      },
      resolveId(id) {
        if (id === "/privacy-regression.tsx")
          return path.resolve("privacy-regression.tsx");
      },
      load(id) {
        if (id.endsWith("/privacy-regression.tsx"))
          return `
import {createRoot} from 'react-dom/client'
import {useState} from 'react'
import {PrivacySettings} from '/src/PrivacySettings'
import '/src/index.css'
const profile={id:'local',name:'开发环境',shared_dirs:['/Users/demo/Project'],read_only_dirs:[],apple_bridge_enabled:true,cli_privacy:{disable_telemetry:true,disable_feedback_survey:true,disable_error_reporting:true,disable_feedback_command:true,disable_bug_command:true,disable_nonessential_traffic:false},translation_base_url:'https://example.org/v1'}
window.calls=[]
window.__TAURI_INTERNALS__={invoke:async(cmd,args)=>{
 window.calls.push([cmd,args])
 if(cmd==='plugin:dialog|message')return 'Ok';
 if(cmd==='plugin:dialog|save')return 'test.tar.gz';
 if(cmd==='check_project_git')return '未发现常见凭据或邮箱配置';
 if(cmd==='restart_shared_vm'){await new Promise(r=>window.finishRestart=r);return true}
 if(cmd==='export_diagnostics_bundle')return {size_bytes:123,included_files:['log']};
 if(cmd==='vm_agent_list_plugins' && window.badList)return {mcp_servers:{}};
 if(cmd==='vm_agent_list_plugins')return {mcp_servers:[{name:'playwright',enabled:true}]};
 if(cmd==='set_cli_privacy')profile.cli_privacy=args.privacy;
 if(cmd==='add_project_dir')profile.read_only_dirs=args.readOnly?[args.dirPath]:[];
 if(cmd.startsWith('clear_'))return 1;
 return {...profile}
}}
function Demo(){
 const [p,set]=useState(profile)
 const [available,setAvailable]=useState(false)
 const [pending,setPending]=useState(true)
 window.setAvailable=setAvailable
 return <div style={{maxWidth:'650px',padding:'16px'}}><PrivacySettings agentStatus={{available}} boot={{log_retention_days:14}} loadBootstrap={async()=>{}} activeProfile={p} updateProfileInState={set} runtime={{profile_id:'local',vm:{state:'running'},mounts_pending_restart:pending,mount_change:'added'}} notify={console.log} refreshRuntime={async(id,options)=>{window.calls.push(["refresh",options]);setPending(false)}} handleRemoveDir={async()=>{}}/></div>
}
createRoot(document.getElementById('root')).render(<Demo/>)
`;
      },
    },
  ],
});
await server.listen();
let b;
try {
  b = await chromium.launch({
    executablePath:
      process.env.CHROME_PATH ||
      "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    headless: true,
  });
  const p = await b.newPage({ viewport: { width: 650, height: 800 } });
  const errors = [];
  p.on("pageerror", (e) => errors.push(e.message));
  p.setDefaultTimeout(4500);
  await p.goto(server.resolvedUrls.local[0] + "privacy-preview");
  await p.getByText("严格静默模式", { exact: true }).waitFor();
  assert.equal(await p.locator("input:checked").count(), 5);

  const click = async (text) => p.getByText(text, { exact: true }).click();
  const args = (cmd) =>
    p.evaluate(
      (c) => window.calls.filter(([key]) => key === c).at(-1)?.[1],
      cmd,
    );
  await click("严格静默模式");
  assert.equal(
    (await args("set_cli_privacy")).privacy.disable_nonessential_traffic,
    true,
  );
  await p.getByText(/等待 Agent 就绪/).waitFor();
  await p.evaluate(() => {
    window.badList = true;
    window.setAvailable(true);
  });
  await p.getByText(/未能读取 MCP 列表/).waitFor();
  await p.evaluate(() => window.setAvailable(false));
  await p.getByText(/等待 Agent 就绪/).waitFor();
  await p.evaluate(() => {
    window.badList = false;
    window.setAvailable(true);
  });
  await p.getByText(/playwright/).waitFor();
  await p.getByText(/新增目录将在重启后挂载/).waitFor();
  await click("立即重启虚拟机");
  assert.ok(await p.getByText("添加只读目录").isDisabled());
  await p.evaluate(() => window.finishRestart());
  await p.getByRole("alert").waitFor({ state: "detached" });
  assert.equal((await args("refresh")).force, true);
  assert.equal((await args("restart_shared_vm")).profileId, "local");
  await click("清理附件");
  assert.equal(
    (await args("clear_project_attachments")).dirPath,
    profilePath(),
  );
  function profilePath() {
    return "/Users/demo/Project";
  }
  await p.locator("select").first().selectOption("ro");
  assert.equal((await args("add_project_dir")).readOnly, true);
  await p.getByText("清理附件", { exact: true }).waitFor({ state: "detached" });
  assert.equal(await p.getByText("清理附件").count(), 0);
  await click("导出诊断包");
  assert.equal(
    (await args("export_diagnostics_bundle")).includeMacosCrashReports,
    false,
  );
  await p.locator("input[type=checkbox]").last().check();
  await click("导出诊断包");
  assert.equal(
    (await args("export_diagnostics_bundle")).includeMacosCrashReports,
    true,
  );
  await click("清空当前翻译缓存");
  assert.equal((await args("clear_translation_cache")).profileId, "local");
  await click("清空本地日志");
  assert.ok(await args("clear_diagnostics_logs"));
  assert.deepEqual(errors, []);
  console.log("PASS privacy UI with simulated Tauri commands");
} finally {
  await b?.close();
  await server.close();
}
