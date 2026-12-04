#!/usr/bin/env node
"use strict";

/**
 * ClauDaddy Guest Agent Daemon (10.200.0.2:9223)
 *
 * Zero-dependency Node.js local control bridge inside the isolated Debian arm64 VM.
 */

const http = require("http");
const fs = require("fs");
const { spawn } = require("child_process");
const { StringDecoder } = require("string_decoder");

const shared = require("./agent/shared-claude");
const statusMod = require("./agent/status");
const sessionsMod = require("./agent/sessions");
const { stripAnsi, writeNdjson, createAuthInstallHandlers } = require("./agent/auth-install");

const BIND_HOST = process.env.CLAUDADDY_AGENT_HOST || "10.200.0.2";
const BIND_PORT = Number(process.env.CLAUDADDY_AGENT_PORT || "9223");
const AUTH_TOKEN = (process.env.CLAUDADDY_AGENT_TOKEN || "").trim();

const runtimeState = {
  activeChatChild: null,
  activeChatCancelled: false,
  activeLoginChild: null,
  installingClaude: false,
};

const getAgentStatus = statusMod.createAgentStatusReader(() => ({
  installingClaude: runtimeState.installingClaude,
  loginInProgress: Boolean(runtimeState.activeLoginChild),
  activeChat: Boolean(runtimeState.activeChatChild),
}));

function readJsonBody(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let total = 0;
    req.on("data", (c) => {
      total += c.length;
      if (total > 8 * 1024 * 1024) {
        reject(new Error("request body too large"));
        req.destroy();
        return;
      }
      chunks.push(c);
    });
    req.on("end", () => {
      if (chunks.length === 0) return resolve({});
      try {
        resolve(JSON.parse(Buffer.concat(chunks).toString("utf8")));
      } catch (e) {
        reject(e);
      }
    });
    req.on("error", reject);
  });
}

function sendJson(res, status, data) {
  const payload = JSON.stringify(data);
  res.writeHead(status, {
    "Content-Type": "application/json; charset=utf-8",
    "Content-Length": Buffer.byteLength(payload),
  });
  res.end(payload);
}

const { handleInstallClaude, handleAuthLogin, handleAuthLogout } = createAuthInstallHandlers({
  readJsonBody,
  sendJson,
  getAgentStatus,
  state: runtimeState,
});

function resolveChatCwd(requestedCwd) {
  if (requestedCwd != null) {
    if (typeof requestedCwd !== "string" || !requestedCwd.startsWith("/")) {
      return { ok: false, error: "工作目录必须是虚拟机内的绝对路径" };
    }
    const candidate = requestedCwd;
    try {
      if (fs.existsSync(candidate) && fs.statSync(candidate).isDirectory()) {
        return { ok: true, cwd: candidate };
      }
    } catch {
      // Fall through to explicit error below
    }
    return {
      ok: false,
      error: `指定的工作目录在虚拟机中尚未挂载或不存在（${candidate}）。若刚刚在侧栏新增/移除了共享目录，请先重启虚拟机使挂载生效后再重试。`,
    };
  }
  const projects = statusMod.listWorkspaceProjects();
  if (projects.length > 0) return { ok: true, cwd: projects[0].guest_path };
  if (fs.existsSync("/workspace")) return { ok: true, cwd: "/workspace" };
  return { ok: true, cwd: "/root" };
}

async function handleChatStream(req, res) {
  const body = await readJsonBody(req);
  const prompt = String(body.prompt || "").trim();
  if (!prompt) return sendJson(res, 400, { error: "empty prompt" });
  if (runtimeState.activeChatChild) {
    return sendJson(res, 409, { error: "上一条任务仍在执行中，请等待完成或先点击停止" });
  }

  let cwd = body.cwd;
  if (typeof body.session_id === "string" && body.session_id.trim()) {
    const transcript = sessionsMod.loadSessionTranscript(body.session_id.trim());
    if (!transcript) return sendJson(res, 404, { error: "找不到要恢复的历史会话" });
    cwd = transcript.cwd;
    if (cwd !== "/workspace" && cwd !== "/root" && !statusMod.listWorkspaceProjects().some(
      mount => cwd === mount.guest_path || cwd.startsWith(mount.guest_path + "/")
    )) return sendJson(res, 409, { error: "历史会话的项目当前未挂载" });
  }
  const cwdRes = resolveChatCwd(cwd);
  if (!cwdRes.ok) {
    return sendJson(res, 400, { error: cwdRes.error });
  }

  const env = statusMod.loadRuntimeEnv();
  const args = [
    "-p",
    "--output-format",
    "stream-json",
    "--verbose",
    "--include-partial-messages",
  ];
  if (typeof body.session_id === "string" && body.session_id.trim()) {
    args.push("--resume", body.session_id.trim());
  }
  if (typeof body.model === "string" && body.model.trim() && body.model !== "auto") {
    args.push("--model", body.model.trim());
  }

  const perm = String(body.permission_mode || "auto");
  if (perm === "plan") {
    args.push("--permission-mode", "plan");
  } else if (perm === "acceptEdits") {
    args.push("--permission-mode", "acceptEdits");
  } else {
    args.push(
      "--permission-mode",
      "acceptEdits",
      "--allowedTools",
      "Bash",
      "Read",
      "Write",
      "Edit",
      "MultiEdit",
      "Glob",
      "Grep",
      "LS",
      "WebFetch",
      "WebSearch",
      "TodoWrite",
      "Task",
      "NotebookEdit",
      "mcp__chrome-devtools__*",
      "mcp__playwright__*",
      "mcp__claudaddy-apple-bridge__*",
    );
  }

  res.writeHead(200, {
    "Content-Type": "application/x-ndjson; charset=utf-8",
    "Cache-Control": "no-cache",
  });

  const child = spawn("claude", args, { cwd: cwdRes.cwd, env });
  runtimeState.activeChatChild = child;
  runtimeState.activeChatCancelled = false;
  child.stdin.end(prompt);

  const stdoutDec = new StringDecoder("utf8");
  const stderrDec = new StringDecoder("utf8");
  let stdoutBuf = "";
  let stderrTail = "";

  child.stdout.on("data", (chunk) => {
    stdoutBuf += stdoutDec.write(chunk);
    let nl = stdoutBuf.indexOf("\n");
    while (nl >= 0) {
      const line = stdoutBuf.slice(0, nl).trim();
      stdoutBuf = stdoutBuf.slice(nl + 1);
      if (line && !res.writableEnded) {
        res.write(`${line}\n`);
      }
      nl = stdoutBuf.indexOf("\n");
    }
  });

  child.stderr.on("data", (chunk) => {
    const txt = stripAnsi(stderrDec.write(chunk));
    if (txt) {
      stderrTail = (stderrTail + txt).slice(-2000);
      writeNdjson(res, { type: "stderr", text: txt });
    }
  });

  res.on("close", () => {
    if (!res.writableEnded && runtimeState.activeChatChild === child) {
      runtimeState.activeChatCancelled = true;
      try {
        child.kill("SIGINT");
      } catch {
        // Ignore
      }
    }
  });

  child.on("close", (code, signal) => {
    stdoutBuf += stdoutDec.end();
    if (stdoutBuf.trim() && !res.writableEnded) {
      res.write(`${stdoutBuf.trim()}\n`);
    }
    const tailErr = stripAnsi(stderrDec.end()).trim();
    if (tailErr) {
      stderrTail = (stderrTail + tailErr).slice(-2000);
      writeNdjson(res, { type: "stderr", text: tailErr });
    }
    const cancelled =
      runtimeState.activeChatChild === child ? runtimeState.activeChatCancelled : false;
    if (runtimeState.activeChatChild === child) {
      runtimeState.activeChatChild = null;
      runtimeState.activeChatCancelled = false;
    }
    writeNdjson(res, {
      type: "stream_end",
      exit_code: typeof code === "number" ? code : signal ? 1 : 0,
      signal: signal || null,
      cancelled,
      stderr: stderrTail.trim(),
    });
    res.end();
  });

  child.on("error", (err) => {
    if (runtimeState.activeChatChild === child) {
      runtimeState.activeChatChild = null;
      runtimeState.activeChatCancelled = false;
    }
    writeNdjson(res, { type: "error", message: err.message });
    writeNdjson(res, { type: "stream_end", exit_code: 1, cancelled: false, stderr: err.message });
    res.end();
  });
}

const server = http.createServer(async (req, res) => {
  if (AUTH_TOKEN) {
    const hdr = req.headers.authorization || "";
    if (hdr !== `Bearer ${AUTH_TOKEN}`) {
      return sendJson(res, 401, { error: "unauthorized" });
    }
  }

  const parsedUrl = new URL(req.url || "/", "http://127.0.0.1");
  const pathname = parsedUrl.pathname;

  try {
    if (req.method === "POST" && pathname === "/v1/console/resize") {
      const { rows, cols } = await readJsonBody(req);
      if (![rows, cols].every(n => Number.isInteger(n) && n > 0 && n <= 65535)) {
        return sendJson(res, 400, { error: "invalid terminal dimensions" });
      }
      const result = await statusMod.execFileAsync("stty",
        ["-F", "/dev/hvc0", "rows", String(rows), "cols", String(cols)], process.env, 3000);
      return sendJson(res, result.ok ? 200 : 503, result.ok ? { ok: true } : { error: result.stderr });
    }
    if (req.method === "GET" && pathname === "/v1/metrics") {
      return sendJson(res, 200, statusMod.readGuestMetrics());
    }
    if (req.method === "GET" && pathname === "/v1/status") {
      return sendJson(res, 200, await getAgentStatus());
    }
    if (req.method === "GET" && pathname === "/v1/sessions") {
      return sendJson(res, 200, { sessions: sessionsMod.listNativeSessions() });
    }
    if (req.method === "GET" && pathname.startsWith("/v1/sessions/")) {
      const sid = decodeURIComponent(pathname.slice("/v1/sessions/".length));
      const data = sessionsMod.loadSessionTranscript(sid);
      if (!data) return sendJson(res, 404, { error: "session not found" });
      return sendJson(res, 200, data);
    }
    if (req.method === "POST" && pathname === "/v1/install-claude") {
      return await handleInstallClaude(req, res);
    }
    if (req.method === "POST" && pathname === "/v1/auth/login") {
      return await handleAuthLogin(req, res);
    }
    if (req.method === "POST" && pathname === "/v1/auth/code") {
      const body = await readJsonBody(req);
      const code = String(body.code || "").trim();
      if (!code) return sendJson(res, 400, { error: "missing authorization code" });
      if (
        !runtimeState.activeLoginChild ||
        !runtimeState.activeLoginChild.stdin ||
        runtimeState.activeLoginChild.stdin.destroyed
      ) {
        return sendJson(res, 409, { error: "当前没有进行中的登录会话，请先点击登录" });
      }
      runtimeState.activeLoginChild.stdin.write(`${code}\n`);
      return sendJson(res, 200, { ok: true });
    }
    if (req.method === "POST" && pathname === "/v1/auth/cancel") {
      if (runtimeState.activeLoginChild) {
        try {
          runtimeState.activeLoginChild.kill("SIGTERM");
        } catch {
          // Ignore
        }
        runtimeState.activeLoginChild = null;
      }
      return sendJson(res, 200, { ok: true });
    }
    if (req.method === "POST" && pathname === "/v1/auth/logout") {
      return await handleAuthLogout(res);
    }
    if (req.method === "POST" && pathname === "/v1/chat/abort") {
      if (runtimeState.activeChatChild) {
        runtimeState.activeChatCancelled = true;
        try {
          runtimeState.activeChatChild.kill("SIGINT");
          const c = runtimeState.activeChatChild;
          setTimeout(() => {
            try {
              c.kill("SIGTERM");
            } catch {
              // Ignore
            }
          }, 1500);
        } catch {
          // Ignore
        }
      }
      return sendJson(res, 200, { ok: true });
    }
    if (req.method === "POST" && pathname === "/v1/chat/stream") {
      return await handleChatStream(req, res);
    }
    return sendJson(res, 404, { error: "not found" });
  } catch (err) {
    return sendJson(res, 500, { error: err && err.message ? err.message : String(err) });
  }
});

if (require.main === module) {
  statusMod.initCpuSample();
  statusMod.ensureOpenUrlScript();
  shared.ensureSharedClaudeMounted();
  shared.syncGuestClaudeLinks();
  server.listen(BIND_PORT, BIND_HOST, () => {
    console.log(`[claudaddy-agent-daemon] listening on http://${BIND_HOST}:${BIND_PORT}`);
    shared.seedSharedClaudeFromLocalAsync();
  });
}

module.exports = { resolveChatCwd };
