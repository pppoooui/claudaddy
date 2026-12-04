"use strict";

const fs = require("fs");
const { spawn } = require("child_process");
const { StringDecoder } = require("string_decoder");

const shared = require("./shared-claude");
const statusMod = require("./status");

function stripAnsi(input) {
  return String(input || "").replace(
    // eslint-disable-next-line no-control-regex
    /\x1B(?:[@-Z\\-_]|\[[0-?]*[ -/]*[@-~])/g,
    "",
  );
}

function writeNdjson(res, obj) {
  if (!res.writableEnded) {
    res.write(`${JSON.stringify(obj)}\n`);
  }
}

function extractOauthUrl(text) {
  const clean = stripAnsi(text);
  const m = clean.match(
    /https:\/\/(?:claude\.ai|platform\.claude\.com|console\.anthropic\.com)\/[^\s"'<>)\]]+/,
  );
  return m ? m[0].replace(/[.,;]+$/, "") : null;
}

function createAuthInstallHandlers({ readJsonBody, sendJson, getAgentStatus, state }) {
  async function handleInstallClaude(req, res) {
    const body = await readJsonBody(req);
    const env = statusMod.loadRuntimeEnv();
    res.writeHead(200, {
      "Content-Type": "application/x-ndjson; charset=utf-8",
      "Cache-Control": "no-cache",
    });
    const isUpdate = Boolean(body.update);
    const hasSharedMount = shared.ensureSharedClaudeMounted();
    if (hasSharedMount) {
      shared.syncGuestClaudeLinks();
    }

    if (!isUpdate && fs.existsSync(shared.SHARED_CLAUDE_BIN)) {
      writeNdjson(res, {
        type: "log",
        text: "检测到全虚拟机共享的官方 Claude Code 已就绪，无需重复下载。",
      });
      const st = await getAgentStatus(true);
      writeNdjson(res, {
        type: "done",
        ok: st.claude_installed,
        exit_code: 0,
        status: st,
        error: st.claude_installed ? null : "共享 Claude Code 检测异常",
      });
      res.end();
      return;
    }

    const ownerToken = shared.makeOwnerToken();
    let acquiredLock = false;
    let stopHeartbeat = () => {};

    if (hasSharedMount) {
      const beforeStamp = statusMod.statStamp(shared.SHARED_CLAUDE_BIN);
      acquiredLock = shared.tryAcquireSharedLock(ownerToken);
      if (!acquiredLock && shared.isSharedInstallLocked()) {
        writeNdjson(res, {
          type: "log",
          text: "另一台虚拟机正在后台下载共享官方 Claude Code（全虚拟机共用，仅需下载一次），等待完成后自动就绪…",
        });
        const deadline = Date.now() + 240_000;
        while (Date.now() < deadline && shared.isSharedInstallLocked()) {
          await new Promise((r) => setTimeout(r, 1000));
          if (!isUpdate && fs.existsSync(shared.SHARED_CLAUDE_BIN) && !shared.isSharedInstallLocked()) {
            break;
          }
        }
        shared.syncGuestClaudeLinks();
        const afterStamp = statusMod.statStamp(shared.SHARED_CLAUDE_BIN);
        const st = await getAgentStatus(true);
        const completedByPeer = isUpdate
          ? st.claude_installed && afterStamp !== beforeStamp && !shared.isSharedInstallLocked()
          : st.claude_installed && !shared.isSharedInstallLocked();
        if (completedByPeer) {
          writeNdjson(res, { type: "done", ok: true, exit_code: 0, status: st, error: null });
          res.end();
          return;
        }
        acquiredLock = shared.tryAcquireSharedLock(ownerToken);
      }

      if (!acquiredLock) {
        const st = await getAgentStatus(true);
        writeNdjson(res, {
          type: "done",
          ok: false,
          exit_code: 1,
          status: st,
          error: "另一台虚拟机仍在占用共享安装锁（等待超时），请稍后重试。",
        });
        res.end();
        return;
      }
      stopHeartbeat = shared.startLockHeartbeat(ownerToken);
    }

    state.installingClaude = true;
    const stageDir = `/tmp/claudaddy-claude-stage-${ownerToken}`;
    if (hasSharedMount) {
      try {
        fs.rmSync(stageDir, { recursive: true, force: true });
        fs.mkdirSync(stageDir, { recursive: true });
      } catch {
        // Ignore
      }
    }

    const pkgSpec = isUpdate
      ? "@anthropic-ai/claude-code@latest"
      : "@anthropic-ai/claude-code";
    const args = hasSharedMount
      ? ["install", "-g", "--prefix", stageDir, "--no-audit", "--no-fund", pkgSpec]
      : ["install", "-g", "--no-audit", "--no-fund", pkgSpec];

    writeNdjson(res, {
      type: "log",
      text: isUpdate
        ? "正在更新全虚拟机共享的最新官方原版 Claude Code…"
        : "正在下载全虚拟机共享的官方原版 Claude Code（仅需下载一次，多虚拟机同时可用）…",
    });

    const child = spawn("npm", args, { env });
    const stdoutDec = new StringDecoder("utf8");
    const stderrDec = new StringDecoder("utf8");
    const emitLog = (dec, chunk) => {
      const txt = stripAnsi(dec.write(chunk)).trim();
      if (txt) writeNdjson(res, { type: "log", text: txt });
    };
    child.stdout.on("data", (c) => emitLog(stdoutDec, c));
    child.stderr.on("data", (c) => emitLog(stderrDec, c));

    const releaseAll = () => {
      try {
        fs.rmSync(stageDir, { recursive: true, force: true });
      } catch {
        // Ignore
      }
      stopHeartbeat();
      if (acquiredLock) shared.releaseSharedLock(ownerToken);
      state.installingClaude = false;
    };

    child.on("close", async (code) => {
      const tailOut = stripAnsi(stdoutDec.end()).trim();
      const tailErr = stripAnsi(stderrDec.end()).trim();
      if (tailOut) writeNdjson(res, { type: "log", text: tailOut });
      if (tailErr) writeNdjson(res, { type: "log", text: tailErr });

      let publishErr = null;
      if (code === 0 && hasSharedMount) {
        try {
          writeNdjson(res, {
            type: "log",
            text: "正在同步到全虚拟机共享目录 (/opt/claudaddy-claude)…",
          });
          await shared.publishStagedToShared(stageDir, ownerToken);
        } catch (e) {
          publishErr = e && e.message ? e.message : String(e);
        }
      }
      releaseAll();

      const st = await getAgentStatus(true);
      const ok = code === 0 && !publishErr && st.claude_installed;
      writeNdjson(res, {
        type: "done",
        ok,
        exit_code: code,
        status: st,
        error: ok
          ? null
          : publishErr || "官方 Claude Code 安装失败，请检查「网络与出口 IP」配置后重试",
      });
      res.end();
    });

    child.on("error", (err) => {
      releaseAll();
      writeNdjson(res, { type: "done", ok: false, error: err.message });
      res.end();
    });
  }

  async function handleAuthLogin(req, res) {
    const body = await readJsonBody(req);
    const env = statusMod.loadRuntimeEnv();
    statusMod.ensureOpenUrlScript();
    try {
      fs.unlinkSync(statusMod.OAUTH_URL_FILE);
    } catch {
      // Ignore
    }
    if (state.activeLoginChild) {
      try {
        state.activeLoginChild.kill("SIGTERM");
      } catch {
        // Ignore
      }
      state.activeLoginChild = null;
    }

    res.writeHead(200, {
      "Content-Type": "application/x-ndjson; charset=utf-8",
      "Cache-Control": "no-cache",
    });

    const args = ["auth", "login"];
    if (body.method === "console") args.push("--console");
    if (typeof body.email === "string" && body.email.trim()) {
      args.push("--email", body.email.trim());
    }

    const loginEnv = { ...env, BROWSER: statusMod.OPEN_URL_SCRIPT, TERM: "dumb" };
    const child = spawn("claude", args, { env: loginEnv });
    state.activeLoginChild = child;

    let emittedUrl = null;
    const emitUrlIfFound = (candidate) => {
      if (candidate && candidate !== emittedUrl) {
        emittedUrl = candidate;
        writeNdjson(res, { type: "auth_url", url: candidate });
      }
    };

    const urlPoll = setInterval(() => {
      try {
        if (fs.existsSync(statusMod.OAUTH_URL_FILE)) {
          const urlTxt = fs.readFileSync(statusMod.OAUTH_URL_FILE, "utf8").trim();
          if (urlTxt.startsWith("https://")) emitUrlIfFound(urlTxt);
        }
      } catch {
        // Ignore
      }
    }, 250);

    const stdoutDec = new StringDecoder("utf8");
    const stderrDec = new StringDecoder("utf8");
    const handleText = (dec, chunk) => {
      const txt = stripAnsi(dec.write(chunk));
      const found = extractOauthUrl(txt);
      if (found) emitUrlIfFound(found);
      const trimmed = txt.trim();
      if (trimmed) writeNdjson(res, { type: "log", text: trimmed });
    };
    child.stdout.on("data", (c) => handleText(stdoutDec, c));
    child.stderr.on("data", (c) => handleText(stderrDec, c));

    const cleanup = () => {
      clearInterval(urlPoll);
      if (state.activeLoginChild === child) state.activeLoginChild = null;
    };

    req.on("close", () => {
      if (!res.writableEnded) {
        cleanup();
        try {
          child.kill("SIGTERM");
        } catch {
          // Ignore
        }
      }
    });

    child.on("close", async (code) => {
      const tail = stripAnsi(stdoutDec.end() + stderrDec.end()).trim();
      if (tail) {
        const found = extractOauthUrl(tail);
        if (found) emitUrlIfFound(found);
        writeNdjson(res, { type: "log", text: tail });
      }
      cleanup();
      const st = await getAgentStatus(true);
      writeNdjson(res, {
        type: "done",
        ok: code === 0 || st.logged_in,
        exit_code: code,
        status: st,
        error: code === 0 || st.logged_in ? null : `登录未完成（退出码 ${code}）`,
      });
      res.end();
    });

    child.on("error", (err) => {
      cleanup();
      writeNdjson(res, { type: "done", ok: false, error: err.message });
      res.end();
    });
  }

  async function handleAuthLogout(res) {
    const env = statusMod.loadRuntimeEnv();
    const logoutRes = await statusMod.execFileAsync("claude", ["auth", "logout"], env, 8000);
    let unlinkErr = null;
    try {
      fs.unlinkSync("/root/.claude/.credentials.json");
    } catch (e) {
      if (e && e.code !== "ENOENT") {
        unlinkErr = e.message || String(e);
      }
    }
    statusMod.invalidateAuthCache();
    const st = await getAgentStatus(true);
    const ok = logoutRes.ok && st.auth_confirmed && !st.logged_in && !unlinkErr;
    const errParts = [];
    if (!logoutRes.ok) {
      const detail = (logoutRes.stderr || logoutRes.stdout || `exit ${logoutRes.code}`).trim();
      errParts.push(`claude auth logout 失败: ${detail}`);
    }
    if (unlinkErr) errParts.push(`清除本地凭据失败: ${unlinkErr}`);
    if (!st.auth_confirmed) errParts.push("无法核实最终认证状态");
    if (st.logged_in) errParts.push("退出后状态校验仍显示已登录");
    return sendJson(res, 200, {
      ok,
      status: st,
      error: ok ? null : errParts.join("；") || "退出登录失败",
    });
  }

  return { handleInstallClaude, handleAuthLogin, handleAuthLogout };
}

module.exports = {
  stripAnsi,
  writeNdjson,
  createAuthInstallHandlers,
};
