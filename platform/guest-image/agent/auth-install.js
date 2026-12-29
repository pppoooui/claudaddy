"use strict";

const crypto = require("crypto");
const fs = require("fs");
const path = require("path");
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
  if (!res.writableEnded && !res.destroyed) {
    try {
      res.write(`${JSON.stringify(obj)}\n`);
    } catch {
      // Ignore write-after-destroy errors
    }
  }
}

function extractOauthUrl(text) {
  const clean = stripAnsi(text);
  const m = clean.match(
    /https:\/\/(?:claude\.ai|platform\.claude\.com|console\.anthropic\.com)\/[^\s"'<>)\]]+/,
  );
  return m ? m[0].replace(/[.,;]+$/, "") : null;
}

function signalProcessGroup(child, signal) {
  if (!child || !child.pid) return;
  try {
    process.kill(-child.pid, signal);
    return;
  } catch (err) {
    if (err && err.code === "ESRCH") return;
  }
  try {
    child.kill(signal);
  } catch {
    // Ignore already exited
  }
}

function killProcessGroupWithEscalation(child, initialSignal = "SIGTERM", escalateMs = 3000) {
  if (!child || !child.pid) return () => {};
  let exited = child.exitCode !== null || child.signalCode !== null;
  if (exited) return () => {};

  signalProcessGroup(child, initialSignal);
  const timer = setTimeout(() => {
    if (!exited && child.exitCode === null && child.signalCode === null) {
      signalProcessGroup(child, "SIGKILL");
    }
  }, escalateMs);
  if (typeof timer.unref === "function") timer.unref();

  const stop = () => {
    exited = true;
    clearTimeout(timer);
  };
  child.once("exit", stop);
  child.once("close", stop);
  return stop;
}

function createAuthInstallHandlers({
  readJsonBody,
  sendJson,
  getAgentStatus,
  state,
  clearUsageCache = () => {},
  accountFile = "/root/.claude.json",
  credentialsFile = "/root/.claude/.credentials.json",
}) {
  function cancelActiveLogin() {
    if (state.activeLoginChild) {
      const child = state.activeLoginChild;
      state.activeLoginChild = null;
      killProcessGroupWithEscalation(child, "SIGTERM", 3000);
    }
  }

  async function handleInstallClaude(req, res) {
    if (state.installingClaude) {
      return sendJson(res, 409, {
        error: "Claude Code 正在安装或更新中，请等待当前任务完成",
      });
    }
    state.installingClaude = true;

    let body;
    try {
      body = await readJsonBody(req);
    } catch (err) {
      state.installingClaude = false;
      throw err;
    }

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
    const sharedWritable = hasSharedMount && shared.isSharedClaudeWritable();

    const finishEarly = (payload) => {
      state.installingClaude = false;
      writeNdjson(res, payload);
      if (!res.writableEnded) res.end();
    };

    if (!isUpdate && fs.existsSync(shared.LOCAL_CLAUDE_BIN)) {
      writeNdjson(res, {
        type: "log",
        text: "检测到官方 Claude Code 已就绪，无需重复下载。",
      });
      const st = await getAgentStatus(true);
      return finishEarly({
        type: "done",
        ok: st.claude_installed,
        exit_code: 0,
        status: st,
        error: st.claude_installed ? null : "Claude Code 检测异常",
      });
    }

    const ownerToken = shared.makeOwnerToken();
    let acquiredLock = false;
    let stopHeartbeat = () => {};

    if (sharedWritable) {
      const beforeStamp = statusMod.statStamp(shared.SHARED_CLAUDE_BIN);
      acquiredLock = shared.tryAcquireSharedLock(ownerToken);
      if (!acquiredLock && shared.isSharedInstallLocked()) {
        writeNdjson(res, {
          type: "log",
          text: "另一台虚拟机正在后台下载共享官方 Claude Code，等待完成后自动就绪…",
        });
        const deadline = Date.now() + 240_000;
        while (
          Date.now() < deadline &&
          shared.isSharedInstallLocked() &&
          !res.destroyed &&
          !res.writableEnded
        ) {
          await new Promise((r) => setTimeout(r, 1000));
          if (!isUpdate && fs.existsSync(shared.SHARED_CLAUDE_BIN) && !shared.isSharedInstallLocked()) {
            break;
          }
        }
        if (res.destroyed || res.writableEnded) {
          state.installingClaude = false;
          return;
        }
        shared.syncGuestClaudeLinks();
        const afterStamp = statusMod.statStamp(shared.SHARED_CLAUDE_BIN);
        const st = await getAgentStatus(true);
        const completedByPeer = isUpdate
          ? st.claude_installed && afterStamp !== beforeStamp && !shared.isSharedInstallLocked()
          : st.claude_installed && !shared.isSharedInstallLocked();
        if (completedByPeer) {
          return finishEarly({ type: "done", ok: true, exit_code: 0, status: st, error: null });
        }
        acquiredLock = shared.tryAcquireSharedLock(ownerToken);
      }

      if (!acquiredLock) {
        const st = await getAgentStatus(true);
        return finishEarly({
          type: "done",
          ok: false,
          exit_code: 1,
          status: st,
          error: "另一台虚拟机仍在占用共享安装锁（等待超时），请稍后重试。",
        });
      }
      stopHeartbeat = shared.startLockHeartbeat(ownerToken);
    }

    const stageDir = `/tmp/claudaddy-claude-stage-${ownerToken}`;
    try {
      fs.rmSync(stageDir, { recursive: true, force: true });
      fs.mkdirSync(stageDir, { recursive: true, mode: 0o700 });
    } catch {
      // Ignore
    }

    const pkgSpec = isUpdate
      ? "@anthropic-ai/claude-code@latest"
      : "@anthropic-ai/claude-code";
    const args = ["install", "-g", "--prefix", stageDir, "--no-audit", "--no-fund", pkgSpec];

    writeNdjson(res, {
      type: "log",
      text: sharedWritable
        ? isUpdate
          ? "正在更新共享目录中的最新官方原版 Claude Code…"
          : "正在下载官方原版 Claude Code…"
        : isUpdate
          ? "正在为当前隔离虚拟机更新最新官方原版 Claude Code…"
          : "正在为当前隔离虚拟机下载官方原版 Claude Code…",
    });

    const child = spawn("npm", args, { env, detached: true });
    if (child.stdin) {
      child.stdin.on("error", () => {});
    }
    const stdoutDec = new StringDecoder("utf8");
    const stderrDec = new StringDecoder("utf8");
    const emitLog = (dec, chunk) => {
      const txt = stripAnsi(dec.write(chunk)).trim();
      if (txt) writeNdjson(res, { type: "log", text: txt });
    };
    child.stdout.on("data", (c) => emitLog(stdoutDec, c));
    child.stderr.on("data", (c) => emitLog(stderrDec, c));

    let released = false;
    let clientClosed = false;
    let stopKillTimer = () => {};
    const releaseAll = () => {
      if (released) return;
      released = true;
      stopKillTimer();
      try {
        fs.rmSync(stageDir, { recursive: true, force: true });
      } catch {
        // Ignore
      }
      stopHeartbeat();
      if (acquiredLock) shared.releaseSharedLock(ownerToken);
      state.installingClaude = false;
    };

    res.on("close", () => {
      if (!res.writableEnded && !released) {
        clientClosed = true;
        stopKillTimer = killProcessGroupWithEscalation(child, "SIGTERM", 3000);
      }
    });

    child.on("close", (code) => {
      (async () => {
        const tailOut = stripAnsi(stdoutDec.end()).trim();
        const tailErr = stripAnsi(stderrDec.end()).trim();
        if (tailOut) writeNdjson(res, { type: "log", text: tailOut });
        if (tailErr) writeNdjson(res, { type: "log", text: tailErr });

        let publishErr = null;
        if (code === 0 && !clientClosed) {
          try {
            if (sharedWritable) {
              writeNdjson(res, {
                type: "log",
                text: "正在原子发布到共享目录 (/opt/claudaddy-claude)…",
              });
              await shared.publishStagedToShared(stageDir, ownerToken);
            } else {
              writeNdjson(res, {
                type: "log",
                text: "正在原子安装到当前虚拟机独立环境 (/usr/local)…",
              });
              await shared.publishStagedToLocal(stageDir, ownerToken);
            }
          } catch (e) {
            publishErr = e && e.message ? e.message : String(e);
          }
        }
        releaseAll();

        if (clientClosed || res.writableEnded) return;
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
        if (!res.writableEnded) res.end();
      })().catch((err) => {
        releaseAll();
        if (!res.writableEnded) {
          writeNdjson(res, {
            type: "done",
            ok: false,
            error: err && err.message ? err.message : String(err),
          });
          res.end();
        }
      });
    });

    child.on("error", (err) => {
      releaseAll();
      if (!res.writableEnded) {
        writeNdjson(res, { type: "done", ok: false, error: err.message });
        res.end();
      }
    });
  }

  async function handleAuthLogin(req, res) {
    const body = await readJsonBody(req);
    const env = statusMod.loadClaudeEnv();
    statusMod.ensureOpenUrlScript();

    cancelActiveLogin();

    // Per-attempt unique OAuth URL file in a 0700 directory (eliminates /tmp hijacking).
    fs.mkdirSync(statusMod.OAUTH_URL_DIR, { recursive: true, mode: 0o700 });
    try {
      fs.chmodSync(statusMod.OAUTH_URL_DIR, 0o700);
    } catch {
      // Ignore
    }
    const attemptUrlFile = path.join(
      statusMod.OAUTH_URL_DIR,
      `oauth-url-${process.pid}-${crypto.randomBytes(12).toString("hex")}.txt`,
    );

    const args = ["auth", "login"];
    if (body.method === "console") args.push("--console");
    if (typeof body.email === "string" && body.email.trim()) {
      const email = body.email.trim();
      if (email.startsWith("-") || /[\r\n\0]/.test(email)) {
        return sendJson(res, 400, { error: "invalid email address" });
      }
      args.push("--email", email);
    }

    res.writeHead(200, {
      "Content-Type": "application/x-ndjson; charset=utf-8",
      "Cache-Control": "no-cache",
    });

    const loginEnv = {
      ...env,
      BROWSER: statusMod.OPEN_URL_SCRIPT,
      CLAUDADDY_OAUTH_URL_FILE: attemptUrlFile,
      TERM: "dumb",
    };
    const child = spawn("claude", args, { env: loginEnv, detached: true });
    if (child.stdin) {
      child.stdin.on("error", () => {});
    }
    state.activeLoginChild = child;

    let emittedUrl = null;
    const emitUrlIfFound = (rawCandidate) => {
      const validated = extractOauthUrl(rawCandidate);
      if (validated && validated !== emittedUrl) {
        emittedUrl = validated;
        writeNdjson(res, { type: "auth_url", url: validated });
      }
    };

    const urlPoll = setInterval(() => {
      try {
        if (fs.existsSync(attemptUrlFile)) {
          const urlTxt = fs.readFileSync(attemptUrlFile, "utf8").trim();
          if (urlTxt) emitUrlIfFound(urlTxt);
        }
      } catch {
        // Ignore
      }
    }, 250);
    if (typeof urlPoll.unref === "function") urlPoll.unref();

    const stdoutDec = new StringDecoder("utf8");
    const stderrDec = new StringDecoder("utf8");
    const handleText = (dec, chunk) => {
      const txt = stripAnsi(dec.write(chunk));
      emitUrlIfFound(txt);
      const trimmed = txt.trim();
      if (trimmed) writeNdjson(res, { type: "log", text: trimmed });
    };
    child.stdout.on("data", (c) => handleText(stdoutDec, c));
    child.stderr.on("data", (c) => handleText(stderrDec, c));

    let cleaned = false;
    let stopKillTimer = () => {};
    const cleanup = () => {
      if (cleaned) return;
      cleaned = true;
      clearInterval(urlPoll);
      stopKillTimer();
      try {
        fs.unlinkSync(attemptUrlFile);
      } catch {
        // Ignore
      }
      if (state.activeLoginChild === child) state.activeLoginChild = null;
    };

    res.on("close", () => {
      if (!res.writableEnded && !cleaned) {
        stopKillTimer = killProcessGroupWithEscalation(child, "SIGTERM", 3000);
        cleanup();
      }
    });

    child.on("close", (code) => {
      (async () => {
        const tail = stripAnsi(stdoutDec.end() + stderrDec.end()).trim();
        if (tail) {
          emitUrlIfFound(tail);
          writeNdjson(res, { type: "log", text: tail });
        }
        cleanup();
        statusMod.invalidateAuthCache();
        clearUsageCache();
        if (res.writableEnded || res.destroyed) return;
        const st = await getAgentStatus(true);
        writeNdjson(res, {
          type: "done",
          ok: code === 0 || st.logged_in,
          exit_code: code,
          status: st,
          error: code === 0 || st.logged_in ? null : `登录未完成（退出码 ${code}）`,
        });
        if (!res.writableEnded) res.end();
      })().catch((err) => {
        cleanup();
        if (!res.writableEnded) {
          writeNdjson(res, {
            type: "done",
            ok: false,
            error: err && err.message ? err.message : String(err),
          });
          res.end();
        }
      });
    });

    child.on("error", (err) => {
      cleanup();
      if (!res.writableEnded) {
        writeNdjson(res, { type: "done", ok: false, error: err.message });
        res.end();
      }
    });
  }

  async function handleAuthLogout(res) {
    const env = statusMod.loadClaudeEnv();
    const logoutRes = await statusMod.execFileAsync("claude", ["auth", "logout"], env, 8000);
    let unlinkErr = null;
    try {
      if (logoutRes.ok) fs.unlinkSync(credentialsFile);
    } catch (e) {
      if (e && e.code !== "ENOENT") {
        unlinkErr = e.message || String(e);
      }
    }
    const errParts = [];
    if (logoutRes.ok) {
      try {
        clearOauthAccount(accountFile);
      } catch {
        errParts.push("已退出，但未能清理本地账户元数据");
      }
    }
    statusMod.invalidateAuthCache();
    clearUsageCache();
    const st = await getAgentStatus(true);
    const ok = logoutRes.ok && st.auth_confirmed && !st.logged_in && !unlinkErr && !errParts.length;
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

  return {
    handleInstallClaude,
    handleAuthLogin,
    handleAuthLogout,
    cancelActiveLogin,
  };
}

function clearOauthAccount(file) {
  let data;
  try {
    if (!fs.lstatSync(file).isFile()) throw Error("unsafe account file");
    data = JSON.parse(fs.readFileSync(file, "utf8"));
  } catch (err) { if (err.code === "ENOENT") return; throw err; }
  if (!data || !Object.hasOwn(data, "oauthAccount")) return;
  delete data.oauthAccount;
  statusMod.writePrivateJson(file, data);
}

module.exports = {
  clearOauthAccount,
  stripAnsi,
  writeNdjson,
  extractOauthUrl,
  signalProcessGroup,
  killProcessGroupWithEscalation,
  createAuthInstallHandlers,
};
