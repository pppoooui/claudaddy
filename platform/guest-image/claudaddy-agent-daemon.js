#!/usr/bin/env node
"use strict";

/**
 * ClauDaddy Guest Agent Daemon (10.200.0.2:9223)
 *
 * Zero-dependency Node.js local control bridge inside the isolated Debian arm64 VM.
 */

const crypto = require("crypto");
const http = require("http");
const fs = require("fs");
const path = require("path");
const { spawn } = require("child_process");
const { StringDecoder } = require("string_decoder");

const shared = require("./agent/shared-claude");
const statusMod = require("./agent/status");
const sessionsMod = require("./agent/sessions");
const {
  stripAnsi,
  writeNdjson,
  signalProcessGroup,
  createAuthInstallHandlers,
} = require("./agent/auth-install");

const BIND_HOST = process.env.CLAUDADDY_AGENT_HOST || "10.200.0.2";
const BIND_PORT = Number(process.env.CLAUDADDY_AGENT_PORT || "9223");
const AGENT_TOKEN_FILE = "/run/claudaddy-config/agent.token";
const MIN_AUTH_TOKEN_LEN = 32;
const MAX_HTTP_RESPONSE_BYTES = 4 * 1024 * 1024;
const UNSAFE_OBJECT_KEYS = new Set(["__proto__", "constructor", "prototype"]);

function loadAuthToken(tokenFile = AGENT_TOKEN_FILE) {
  let token = "";
  try {
    token = fs.readFileSync(tokenFile, "utf8").trim();
  } catch {
    // Fallback to process.env for backward compatibility with older host configs
  }
  if (!token && typeof process.env.CLAUDADDY_AGENT_TOKEN === "string") {
    token = process.env.CLAUDADDY_AGENT_TOKEN.trim();
  }
  // Immediately scrub from process.env so no child process (Chromium, Claude Bash, MCP, npm) inherits it.
  delete process.env.CLAUDADDY_AGENT_TOKEN;
  return token;
}

const AUTH_TOKEN = loadAuthToken();

function isAuthTokenConfigured(expectedToken = AUTH_TOKEN) {
  return typeof expectedToken === "string" && expectedToken.length >= MIN_AUTH_TOKEN_LEN;
}

function timingSafeBearerMatch(authHeader, expectedToken = AUTH_TOKEN) {
  if (!isAuthTokenConfigured(expectedToken)) return false;
  if (typeof authHeader !== "string") return false;
  const expected = `Bearer ${expectedToken}`;
  const actualBuf = Buffer.from(authHeader, "utf8");
  const expectedBuf = Buffer.from(expected, "utf8");
  if (actualBuf.length !== expectedBuf.length) return false;
  return crypto.timingSafeEqual(actualBuf, expectedBuf);
}

function checkHttpRequestSecurity(req, expectedToken = AUTH_TOKEN) {
  // Reject any browser-originated request carrying an Origin header (blocks cross-origin CSRF).
  if (req.headers && req.headers.origin !== undefined) {
    return { ok: false, status: 403, error: "forbidden origin" };
  }
  // Fail-closed authentication: reject if token is missing/short or does not match in constant time.
  const hdr = req.headers ? req.headers.authorization || "" : "";
  if (!timingSafeBearerMatch(hdr, expectedToken)) {
    return { ok: false, status: 401, error: "unauthorized" };
  }
  const method = String(req.method || "GET").toUpperCase();
  if (method === "POST" || method === "PUT" || method === "PATCH") {
    const ct = String((req.headers && req.headers["content-type"]) || "")
      .trim()
      .toLowerCase();
    if (!ct.startsWith("application/json")) {
      return { ok: false, status: 415, error: "content-type must be application/json" };
    }
  }
  return { ok: true };
}

const runtimeState = {
  activeChatChild: null,
  activeChatCancelled: false,
  activeChatAbortFn: null,
  activeLoginChild: null,
  installingClaude: false,
};

let cachedUsage = null;
let cachedUsageAt = 0;

function clearUsageCache() {
  cachedUsage = null;
  cachedUsageAt = 0;
}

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
  if (res.headersSent || res.writableEnded) return;
  const payload = JSON.stringify(data);
  res.writeHead(status, {
    "Content-Type": "application/json; charset=utf-8",
    "Content-Length": Buffer.byteLength(payload),
  });
  res.end(payload);
}

const BROWSER_TRANSLATION_POLICY = {
  TranslateEnabled: true,
  ExtensionSettings: {
    aapbdbdomjkkjkaonfhkkikfgjllcleb: {
      installation_mode: "force_installed",
      update_url: "https://clients2.google.com/service/update2/crx",
    },
    bpoadfkcbjbfhfodiogcnhhhpibjhbnh: {
      installation_mode: "force_installed",
      update_url: "https://clients2.google.com/service/update2/crx",
    },
  },
};

async function hasSystemdUnit(unitName) {
  const res = await statusMod.execFileAsync("systemctl", ["cat", unitName], process.env, 3000);
  return res.ok;
}

async function stopChromiumGracefully(useSystemd) {
  if (useSystemd) {
    await statusMod.execFileAsync(
      "systemctl",
      ["stop", "claudaddy-chromium.service"],
      process.env,
      10000,
    );
    return;
  }
  await statusMod.execFileAsync(
    "pkill",
    ["-TERM", "-f", "remote-debugging-port=9222"],
    process.env,
    3000,
  );
  const deadline = Date.now() + 5000;
  while (Date.now() < deadline) {
    const check = await statusMod.execFileAsync(
      "pgrep",
      ["-f", "remote-debugging-port=9222"],
      process.env,
      2000,
    );
    if (!check.ok) break;
    await new Promise((r) => setTimeout(r, 200));
  }
}

/**
 * Force-install Google Translate + Immersive Translate while keeping the VM's
 * Accept-Language / fingerprint untouched, stopping Chromium cleanly before
 * updating Preferences atomically, then starting Chromium via systemd (or launcher).
 */
async function installBrowserTranslationExtensions(forceRestart = true) {
  const policyDir = "/etc/chromium/policies/managed";
  fs.mkdirSync(policyDir, { recursive: true });
  writeJsonAtomic(`${policyDir}/claudaddy-translate.json`, BROWSER_TRANSLATION_POLICY, 0o644);

  const extensionsRoot = "/var/lib/claudaddy/chromium-profile/Default/Extensions";
  const alreadyInstalled =
    fs.existsSync(`${extensionsRoot}/aapbdbdomjkkjkaonfhkkikfgjllcleb`) &&
    fs.existsSync(`${extensionsRoot}/bpoadfkcbjbfhfodiogcnhhhpibjhbnh`);
  if (!forceRestart && alreadyInstalled) {
    return {
      ok: true,
      restarted: false,
      extensions: ["google-translate", "immersive-translate"],
      target_language: "zh-CN",
    };
  }

  const useSystemd = await hasSystemdUnit("claudaddy-chromium.service");
  await stopChromiumGracefully(useSystemd);

  const profileDir = "/var/lib/claudaddy/chromium-profile/Default";
  fs.mkdirSync(profileDir, { recursive: true });
  const prefsPath = `${profileDir}/Preferences`;
  let prefs = {};
  try {
    const parsed = JSON.parse(fs.readFileSync(prefsPath, "utf8"));
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      prefs = parsed;
    }
  } catch {
    prefs = {};
  }
  prefs.translate_recent_target = "zh-CN";
  const allow =
    prefs.translate_allowlists &&
    typeof prefs.translate_allowlists === "object" &&
    !Array.isArray(prefs.translate_allowlists)
      ? prefs.translate_allowlists
      : {};
  for (const language of "en ja ko fr de es it pt ru ar hi id th vi tr nl pl sv uk".split(" ")) {
    allow[language] = "zh-CN";
  }
  prefs.translate_allowlists = allow;
  writeJsonAtomic(prefsPath, prefs, 0o600);

  // Preserve ownership for dedicated unprivileged browser user if present.
  await statusMod.execFileAsync(
    "chown",
    ["-R", "claudaddy-browser:claudaddy-browser", "/var/lib/claudaddy/chromium-profile"],
    process.env,
    5000,
  );

  if (useSystemd) {
    await statusMod.execFileAsync(
      "systemctl",
      ["start", "claudaddy-chromium.service"],
      process.env,
      10000,
    );
  } else if (fs.existsSync("/usr/local/sbin/claudaddy-chromium-launch.sh")) {
    const child = spawn("/usr/local/sbin/claudaddy-chromium-launch.sh", [], {
      detached: true,
      stdio: "ignore",
    });
    child.on("error", () => {});
    child.unref();
  }

  return {
    ok: true,
    restarted: true,
    extensions: ["google-translate", "immersive-translate"],
    target_language: "zh-CN",
  };
}

const { handleInstallClaude, handleAuthLogin, handleAuthLogout, cancelActiveLogin } =
  createAuthInstallHandlers({
    readJsonBody,
    sendJson,
    getAgentStatus,
    state: runtimeState,
    clearUsageCache,
  });

function hasDotDotSegment(rawPath) {
  if (typeof rawPath !== "string") return true;
  if (rawPath.includes("\0") || rawPath.includes("\\")) return true;
  return rawPath.split("/").some((seg) => seg === "..");
}

function isContainedInRealRoot(realCwd, realRoot) {
  const rel = path.posix.relative(realRoot, realCwd);
  return rel === "" || (!rel.startsWith("..") && !path.posix.isAbsolute(rel));
}

function resolveSafeCwd(requestedCwd, options = {}) {
  const { allowedRoots = null, exactRoots = null, enforceMountedRoots = false } = options || {};

  if (requestedCwd != null) {
    if (typeof requestedCwd !== "string" || !requestedCwd.startsWith("/")) {
      return { ok: false, error: "工作目录必须是虚拟机内的绝对路径" };
    }
    if (hasDotDotSegment(requestedCwd)) {
      return { ok: false, error: "工作目录不允许包含 '..' 路径穿越段" };
    }
    let realCwd;
    try {
      const st = fs.statSync(requestedCwd);
      if (!st.isDirectory()) {
        return {
          ok: false,
          error: `指定的工作目录不是有效目录（${requestedCwd}）`,
        };
      }
      realCwd = fs.realpathSync(requestedCwd);
    } catch {
      return {
        ok: false,
        error: `指定的工作目录在虚拟机中尚未挂载或不存在（${requestedCwd}）。若刚刚在侧栏新增/移除了共享目录，请先重启虚拟机使挂载生效后再重试。`,
      };
    }

    const prefixRoots = Array.isArray(allowedRoots)
      ? allowedRoots
      : enforceMountedRoots
        ? statusMod.listWorkspaceProjects().map((m) => m.guest_path)
        : null;
    const exactAllowed = Array.isArray(exactRoots)
      ? exactRoots
      : enforceMountedRoots
        ? ["/workspace", "/root"]
        : [];

    if (prefixRoots !== null) {
      let contained = false;
      for (const rootPath of exactAllowed) {
        try {
          if (realCwd === fs.realpathSync(rootPath)) {
            contained = true;
            break;
          }
        } catch {
          // Skip missing root
        }
      }
      if (!contained) {
        for (const rootPath of prefixRoots) {
          try {
            const realRoot = fs.realpathSync(rootPath);
            if (isContainedInRealRoot(realCwd, realRoot)) {
              contained = true;
              break;
            }
          } catch {
            // Skip missing root
          }
        }
      }
      if (!contained) {
        return {
          ok: false,
          error: `工作目录超出当前已挂载的授权项目范围（${requestedCwd}）`,
        };
      }
    }

    return { ok: true, cwd: realCwd };
  }

  const projects = statusMod.listWorkspaceProjects();
  if (projects.length > 0) return { ok: true, cwd: projects[0].guest_path };
  if (fs.existsSync("/workspace")) return { ok: true, cwd: "/workspace" };
  return { ok: true, cwd: "/root" };
}

const resolveChatCwd = resolveSafeCwd;

function createChatAbortController(child) {
  let escalated = false;
  let termTimer = null;
  let killTimer = null;
  const clearTimers = () => {
    if (termTimer) {
      clearTimeout(termTimer);
      termTimer = null;
    }
    if (killTimer) {
      clearTimeout(killTimer);
      killTimer = null;
    }
  };
  const abort = () => {
    if (escalated) return;
    escalated = true;
    signalProcessGroup(child, "SIGINT");
    termTimer = setTimeout(() => {
      if (child.exitCode === null && child.signalCode === null) {
        signalProcessGroup(child, "SIGTERM");
      }
      killTimer = setTimeout(() => {
        if (child.exitCode === null && child.signalCode === null) {
          signalProcessGroup(child, "SIGKILL");
        }
      }, 3000);
      if (typeof killTimer.unref === "function") killTimer.unref();
    }, 1500);
    if (typeof termTimer.unref === "function") termTimer.unref();
  };
  child.once("exit", clearTimers);
  child.once("close", clearTimers);
  return { abort, clearTimers };
}

const VALID_AUTO_COMPACT_WINDOWS = [300000, 400000, 500000, 600000, 1000000];

function compactSettingsArgs(windowTokens) {
  if (windowTokens == null) return [];
  if (!VALID_AUTO_COMPACT_WINDOWS.includes(windowTokens)) return null;
  return ["--settings", JSON.stringify({ autoCompactWindow: windowTokens })];
}

function applyCompactWindowEnv(env, windowTokens) {
  if (windowTokens == null) {
    delete env.CLAUDE_CODE_AUTO_COMPACT_WINDOW;
    return true;
  }
  if (!VALID_AUTO_COMPACT_WINDOWS.includes(windowTokens)) return false;
  env.CLAUDE_CODE_AUTO_COMPACT_WINDOW = String(windowTokens);
  return true;
}

async function handleChatStream(req, res) {
  const body = await readJsonBody(req);
  const prompt = String(body.prompt || "").trim();
  if (!prompt) return sendJson(res, 400, { error: "empty prompt" });
  if (runtimeState.activeChatChild) {
    return sendJson(res, 409, { error: "上一条任务仍在执行中，请等待完成或先点击停止" });
  }

  let cwd = body.cwd;
  const resumingSession = typeof body.session_id === "string" && body.session_id.trim();
  if (resumingSession) {
    const transcript = sessionsMod.loadSessionTranscript(resumingSession);
    if (!transcript) return sendJson(res, 404, { error: "找不到要恢复的历史会话" });
    cwd = transcript.cwd;
    const sessionCwdRes = resolveSafeCwd(cwd, { enforceMountedRoots: true });
    if (!sessionCwdRes.ok) {
      return sendJson(res, 409, { error: "历史会话的项目当前未挂载或路径不合法" });
    }
  }
  const cwdRes = resolveSafeCwd(cwd, { enforceMountedRoots: true });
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
  const compactArgs = compactSettingsArgs(body.auto_compact_window);
  if (!compactArgs || !applyCompactWindowEnv(env, body.auto_compact_window)) {
    return sendJson(res, 400, { error: "invalid auto compact window" });
  }
  args.push(...compactArgs);
  if (resumingSession) {
    args.push("--resume", resumingSession);
  }
  if (typeof body.model === "string" && body.model.trim() && body.model !== "auto") {
    const model = body.model.trim();
    if (model.startsWith("-") || /[\r\n\0]/.test(model)) {
      return sendJson(res, 400, { error: "invalid model" });
    }
    args.push("--model", model);
  }
  if (typeof body.effort === "string" && ["low", "medium", "high", "xhigh", "max"].includes(body.effort)) {
    args.push("--effort", body.effort);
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
      "Agent",
      "Skill",
      "ToolSearch",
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

  // Spawn in its own process group (detached: true) so abort/disconnect kills all descendant tools/MCPs.
  const child = spawn("claude", args, { cwd: cwdRes.cwd, env, detached: true });
  const abortCtrl = createChatAbortController(child);
  runtimeState.activeChatChild = child;
  runtimeState.activeChatCancelled = false;
  runtimeState.activeChatAbortFn = abortCtrl.abort;

  if (child.stdin) {
    child.stdin.on("error", () => {});
    try {
      child.stdin.end(prompt);
    } catch {
      // Ignore immediate stdin write error
    }
  }

  const stdoutDec = new StringDecoder("utf8");
  const stderrDec = new StringDecoder("utf8");
  let stdoutBuf = "";
  let stderrTail = "";
  let finalized = false;
  let drainTimer = null;
  let pausedForBackpressure = false;

  const onResDrain = () => {
    if (pausedForBackpressure) {
      pausedForBackpressure = false;
      if (child.stdout && !child.stdout.destroyed) child.stdout.resume();
      if (child.stderr && !child.stderr.destroyed) child.stderr.resume();
    }
  };
  res.on("drain", onResDrain);

  const writeWithBackpressure = (str) => {
    if (res.writableEnded || res.destroyed) return;
    let ok = true;
    try {
      ok = res.write(str);
    } catch {
      return;
    }
    if (!ok && !pausedForBackpressure) {
      pausedForBackpressure = true;
      if (child.stdout && !child.stdout.destroyed) child.stdout.pause();
      if (child.stderr && !child.stderr.destroyed) child.stderr.pause();
    }
  };

  child.stdout.on("data", (chunk) => {
    stdoutBuf += stdoutDec.write(chunk);
    let nl = stdoutBuf.indexOf("\n");
    while (nl >= 0) {
      const line = stdoutBuf.slice(0, nl).trim();
      stdoutBuf = stdoutBuf.slice(nl + 1);
      if (line) {
        writeWithBackpressure(`${line}\n`);
      }
      nl = stdoutBuf.indexOf("\n");
    }
  });

  child.stderr.on("data", (chunk) => {
    const txt = stripAnsi(stderrDec.write(chunk));
    if (txt) {
      stderrTail = (stderrTail + txt).slice(-2000);
      writeWithBackpressure(`${JSON.stringify({ type: "stderr", text: txt })}\n`);
    }
  });

  const finalize = (code, signal, spawnErr = null) => {
    if (finalized) return;
    finalized = true;
    if (drainTimer) {
      clearTimeout(drainTimer);
      drainTimer = null;
    }
    abortCtrl.clearTimers();
    res.removeListener("drain", onResDrain);

    stdoutBuf += stdoutDec.end();
    if (stdoutBuf.trim() && !res.writableEnded && !res.destroyed) {
      try {
        res.write(`${stdoutBuf.trim()}\n`);
      } catch {
        // Ignore
      }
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
      runtimeState.activeChatAbortFn = null;
    }

    if (spawnErr) {
      writeNdjson(res, { type: "error", message: spawnErr.message });
      writeNdjson(res, {
        type: "stream_end",
        exit_code: 1,
        signal: null,
        cancelled: false,
        stderr: spawnErr.message,
      });
    } else {
      writeNdjson(res, {
        type: "stream_end",
        exit_code: typeof code === "number" ? code : signal ? 1 : 0,
        signal: signal || null,
        cancelled,
        stderr: stderrTail.trim(),
      });
    }
    if (!res.writableEnded) res.end();
  };

  res.on("close", () => {
    if (!res.writableEnded && runtimeState.activeChatChild === child) {
      runtimeState.activeChatCancelled = true;
      abortCtrl.abort();
    }
  });

  // If Claude exits but a background sub-process inherited stdout/stderr, `close` would never fire.
  // Start a short 1500ms drain timer on `exit` to destroy lingering stdio streams and release activeChatChild.
  child.on("exit", (code, signal) => {
    if (finalized) return;
    drainTimer = setTimeout(() => {
      if (finalized) return;
      try {
        if (child.stdout && !child.stdout.destroyed) child.stdout.destroy();
      } catch {
        // Ignore
      }
      try {
        if (child.stderr && !child.stderr.destroyed) child.stderr.destroy();
      } catch {
        // Ignore
      }
      signalProcessGroup(child, "SIGKILL");
      finalize(code, signal);
    }, 1500);
    if (typeof drainTimer.unref === "function") drainTimer.unref();
  });

  child.on("close", (code, signal) => {
    finalize(code, signal);
  });

  child.on("error", (err) => {
    finalize(1, null, err);
  });
}

let provisioning;
async function setupSSH(key) {
  if (!/^ssh-ed25519 [A-Za-z0-9+/]{68}$/.test(key)) throw Error("invalid public key");
  const run = require("util").promisify(require("child_process").execFile);
  if (!fs.existsSync("/usr/sbin/sshd")) {
    await run("systemctl", ["mask", "ssh.service", "ssh.socket"]);
    await run("apt-get", ["-o", "Acquire::Languages=none", "-o", "Acquire::Retries=1", "update"], {
      timeout: 90000,
    });
    await run(
      "apt-get",
      ["install", "-y", "--no-install-recommends", "openssh-server"],
      { timeout: 90000, env: { ...statusMod.loadRuntimeEnv(), DEBIAN_FRONTEND: "noninteractive" } },
    );
  }
  const host = "/root/.claudaddy-host";
  if (!fs.existsSync(host)) await run("ssh-keygen", ["-t", "ed25519", "-N", "", "-f", host]);
  fs.mkdirSync("/run/sshd", { recursive: true });
  fs.writeFileSync("/run/cd-key", key + "\n", { mode: 0o600 });
  fs.writeFileSync(
    "/run/cd-ssh",
    [
      "HostKey " + host,
      "AllowUsers root",
      "UsePAM yes",
      "AuthenticationMethods publickey",
      "AuthorizedKeysFile /run/cd-key",
      "AllowTcpForwarding local",
      "AllowAgentForwarding no",
      "AllowStreamLocalForwarding local",
      "Subsystem sftp internal-sftp",
      "",
    ].join("\n"),
  );
  await run("sync", []);
  const publicHost = await run("ssh-keygen", ["-y", "-f", host]);
  return { host: publicHost.stdout, projects: statusMod.listWorkspaceProjects() };
}

const CLAUDE_JSON_PATH = "/root/.claude.json";
const CLAUDE_SETTINGS_PATH = "/root/.claude/settings.json";
const CLAUDE_INSTALLED_PLUGINS_PATH = "/root/.claude/plugins/installed_plugins.json";
const CLAUDE_SKILLS_DIR = "/root/.claude/skills";
const CLAUDE_COMMANDS_DIR = "/root/.claude/commands";
const MANAGED_MCP_NAMES = new Set(["chrome-devtools", "playwright", "claudaddy-apple-bridge"]);

function isUnsafeObjectKey(key) {
  return UNSAFE_OBJECT_KEYS.has(key);
}

function cloneSafeMap(obj) {
  const out = {};
  if (!obj || typeof obj !== "object" || Array.isArray(obj)) return out;
  for (const [k, v] of Object.entries(obj)) {
    if (isUnsafeObjectKey(k)) continue;
    out[k] = v;
  }
  return out;
}

function readJsonFileSafe(filePath, fallback) {
  try {
    return JSON.parse(fs.readFileSync(filePath, "utf8"));
  } catch {
    return fallback;
  }
}

function readJsonFileStrict(filePath) {
  let raw;
  try {
    raw = fs.readFileSync(filePath, "utf8");
  } catch (err) {
    if (err && err.code === "ENOENT") return {};
    throw new Error(`无法读取配置文件 ${filePath}: ${err && err.message ? err.message : err}`);
  }
  let parsed;
  try {
    parsed = JSON.parse(raw);
  } catch (err) {
    throw new Error(
      `配置文件 ${filePath} JSON 解析失败，已中止写入以防止覆盖原有配置: ${err && err.message ? err.message : err}`,
    );
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error(`配置文件 ${filePath} 不是有效的 JSON 对象，已中止写入`);
  }
  return parsed;
}

function writeJsonAtomic(filePath, data, mode = 0o600) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  const tmp = `${filePath}.tmp.${process.pid}.${Date.now()}.${crypto.randomBytes(4).toString("hex")}`;
  const fd = fs.openSync(tmp, "w", mode);
  try {
    fs.writeFileSync(fd, `${JSON.stringify(data, null, 2)}\n`);
    fs.fsyncSync(fd);
  } finally {
    fs.closeSync(fd);
  }
  fs.renameSync(tmp, filePath);
}

function listPluginsState() {
  const claudeCfg = readJsonFileSafe(CLAUDE_JSON_PATH, {});
  const settings = readJsonFileSafe(CLAUDE_SETTINGS_PATH, {});
  const installedRaw = readJsonFileSafe(CLAUDE_INSTALLED_PLUGINS_PATH, {});

  const enabledMcp = cloneSafeMap(claudeCfg && claudeCfg.mcpServers);
  const disabledMcp = cloneSafeMap(claudeCfg && claudeCfg.claudaddyDisabledMcpServers);

  const mcpServers = [];
  const seenMcp = new Set();
  for (const [name, cfg] of Object.entries(enabledMcp)) {
    seenMcp.add(name);
    mcpServers.push({
      name,
      enabled: true,
      managed: MANAGED_MCP_NAMES.has(name),
      transport: cfg && typeof cfg.url === "string" ? String(cfg.type || "http") : "stdio",
      command: cfg && typeof cfg.command === "string" ? cfg.command : "",
      args: cfg && Array.isArray(cfg.args) ? cfg.args.map(String) : [],
      url: cfg && typeof cfg.url === "string" ? cfg.url : "",
    });
  }
  for (const [name, cfg] of Object.entries(disabledMcp)) {
    if (seenMcp.has(name)) continue;
    mcpServers.push({
      name,
      enabled: false,
      managed: MANAGED_MCP_NAMES.has(name),
      transport: cfg && typeof cfg.url === "string" ? String(cfg.type || "http") : "stdio",
      command: cfg && typeof cfg.command === "string" ? cfg.command : "",
      args: cfg && Array.isArray(cfg.args) ? cfg.args.map(String) : [],
      url: cfg && typeof cfg.url === "string" ? cfg.url : "",
    });
  }
  mcpServers.sort((a, b) => Number(b.managed) - Number(a.managed) || a.name.localeCompare(b.name));

  const enabledMap = cloneSafeMap(settings && settings.enabledPlugins);
  const pluginEntries =
    installedRaw && typeof installedRaw.plugins === "object" && !Array.isArray(installedRaw.plugins)
      ? installedRaw.plugins
      : installedRaw && typeof installedRaw === "object" && !Array.isArray(installedRaw)
        ? installedRaw
        : {};
  const plugins = [];
  const seenPlugins = new Set();
  for (const [id, meta] of Object.entries(pluginEntries)) {
    if (!id || id === "version" || isUnsafeObjectKey(id)) continue;
    seenPlugins.add(id);
    const entry = Array.isArray(meta) ? meta[0] || {} : meta || {};
    plugins.push({
      id,
      version: typeof entry.version === "string" ? entry.version : "",
      scope: typeof entry.scope === "string" ? entry.scope : "user",
      enabled: enabledMap[id] !== false,
      installed_at: typeof entry.installedAt === "string" ? entry.installedAt : "",
    });
  }
  for (const [id, enabled] of Object.entries(enabledMap)) {
    if (seenPlugins.has(id)) continue;
    plugins.push({
      id,
      version: "",
      scope: "settings",
      enabled: Boolean(enabled),
      installed_at: "",
    });
  }

  const skills = [];
  try {
    if (fs.existsSync(CLAUDE_SKILLS_DIR)) {
      for (const ent of fs.readdirSync(CLAUDE_SKILLS_DIR, { withFileTypes: true })) {
        if (ent.name.startsWith(".")) continue;
        if (ent.isDirectory() || ent.name.endsWith(".md")) {
          skills.push({
            name: ent.name.replace(/\.md$/, ""),
            kind: "skill",
            path: path.join(CLAUDE_SKILLS_DIR, ent.name),
          });
        }
      }
    }
  } catch {
    // Ignore missing skills dir
  }
  try {
    if (fs.existsSync(CLAUDE_COMMANDS_DIR)) {
      for (const ent of fs.readdirSync(CLAUDE_COMMANDS_DIR, { withFileTypes: true })) {
        if (ent.name.startsWith(".") || !ent.name.endsWith(".md")) continue;
        skills.push({
          name: `/${ent.name.replace(/\.md$/, "")}`,
          kind: "command",
          path: path.join(CLAUDE_COMMANDS_DIR, ent.name),
        });
      }
    }
  } catch {
    // Ignore missing commands dir
  }

  return { mcp_servers: mcpServers, plugins, skills };
}

function validateMcpName(rawName) {
  const name = String(rawName || "").trim();
  if (!name || isUnsafeObjectKey(name) || !/^[a-zA-Z0-9._-]{1,64}$/.test(name)) {
    throw new Error("MCP 名称不合法（仅支持字母、数字、点、横线和下划线，1-64 字符）");
  }
  return name;
}

function toggleMcpServer(name, enabled, cfgPath = CLAUDE_JSON_PATH) {
  const trimmed = validateMcpName(name);
  const cfg = readJsonFileStrict(cfgPath);
  const active = cloneSafeMap(cfg.mcpServers);
  const disabled = cloneSafeMap(cfg.claudaddyDisabledMcpServers);

  if (enabled) {
    if (Object.prototype.hasOwnProperty.call(disabled, trimmed)) {
      active[trimmed] = disabled[trimmed];
      delete disabled[trimmed];
    }
  } else if (Object.prototype.hasOwnProperty.call(active, trimmed)) {
    disabled[trimmed] = active[trimmed];
    delete active[trimmed];
  }
  writeJsonAtomic(cfgPath, {
    ...cfg,
    mcpServers: active,
    claudaddyDisabledMcpServers: disabled,
  });
  return listPluginsState();
}

function addMcpServer(body, cfgPath = CLAUDE_JSON_PATH) {
  const name = validateMcpName(body && body.name);
  const transport = String((body && body.transport) || "stdio").trim();
  let entry;
  if (transport === "http" || transport === "sse") {
    const url = String((body && body.url) || "").trim();
    if (!/^https?:\/\//i.test(url)) throw new Error("远程 MCP 地址必须以 http:// 或 https:// 开头");
    entry = { type: transport, url };
  } else {
    const command = String((body && body.command) || "").trim();
    if (!command) throw new Error("请输入启动命令（例如 npx / uvx / python3）");
    const args = Array.isArray(body && body.args)
      ? body.args.map((a) => String(a).trim()).filter(Boolean)
      : String((body && body.args) || "")
          .split(/\s+/)
          .map((a) => a.trim())
          .filter(Boolean);
    entry = { command, args };
  }

  const cfg = readJsonFileStrict(cfgPath);
  const active = cloneSafeMap(cfg.mcpServers);
  const disabled = cloneSafeMap(cfg.claudaddyDisabledMcpServers);
  active[name] = entry;
  delete disabled[name];
  writeJsonAtomic(cfgPath, {
    ...cfg,
    mcpServers: active,
    claudaddyDisabledMcpServers: disabled,
  });
  return listPluginsState();
}

function removeMcpServer(name, cfgPath = CLAUDE_JSON_PATH) {
  const trimmed = validateMcpName(name);
  const cfg = readJsonFileStrict(cfgPath);
  const active = cloneSafeMap(cfg.mcpServers);
  const disabled = cloneSafeMap(cfg.claudaddyDisabledMcpServers);
  delete active[trimmed];
  delete disabled[trimmed];
  writeJsonAtomic(cfgPath, {
    ...cfg,
    mcpServers: active,
    claudaddyDisabledMcpServers: disabled,
  });
  return listPluginsState();
}

async function runPluginCli(body) {
  const action = String((body && body.action) || "").trim();
  const target = String((body && body.target) || "").trim();
  if (!["install", "uninstall", "enable", "disable"].includes(action)) {
    throw new Error("不支持的插件操作");
  }
  if (!target || target.length > 180 || target.startsWith("-") || /[\r\n\0]/.test(target)) {
    throw new Error("无效的插件名称或来源");
  }
  const env = statusMod.loadRuntimeEnv();
  const res = await statusMod.execFileAsync("claude", ["plugin", action, "--", target], env, 60000);
  if (!res.ok) {
    throw new Error(stripAnsi((res.stderr || res.stdout || "").trim()) || `claude plugin ${action} 失败`);
  }
  return {
    ok: true,
    output: stripAnsi((res.stdout || res.stderr || "").trim()),
    state: listPluginsState(),
  };
}

const DEFAULT_CLAUDE_MODELS = [
  { id: "opus", label: "Opus (最新)", family: "opus", primary: true },
  { id: "sonnet", label: "Sonnet (最新)", family: "sonnet", primary: true },
  { id: "fable", label: "Fable (最新)", family: "fable", primary: true },
  { id: "haiku", label: "Haiku (最新)", family: "haiku", primary: true },
  { id: "claude-opus-5-6", label: "Opus 5.6", family: "opus", primary: false },
  { id: "claude-sonnet-5-6", label: "Sonnet 5.6", family: "sonnet", primary: false },
  { id: "claude-opus-5-5", label: "Opus 5.5", family: "opus", primary: false },
  { id: "claude-sonnet-5-5", label: "Sonnet 5.5", family: "sonnet", primary: false },
  { id: "claude-fable-5-2", label: "Fable 5.2", family: "fable", primary: false },
  { id: "claude-haiku-5-5", label: "Haiku 5.5", family: "haiku", primary: false },
  { id: "claude-haiku-4-5", label: "Haiku 4.5", family: "haiku", primary: false },
];

function formatClaudeModelLabel(id) {
  if (!id || typeof id !== "string") return "";
  const lower = id.toLowerCase();
  if (lower === "opus") return "Opus (最新)";
  if (lower === "sonnet") return "Sonnet (最新)";
  if (lower === "fable") return "Fable (最新)";
  if (lower === "haiku") return "Haiku (最新)";
  if (!lower.startsWith("claude-")) return id;
  const parts = lower.slice("claude-".length).split("-");
  const family = parts[0];
  if (!family) return id;
  const nums = [];
  for (let i = 1; i < parts.length; i += 1) {
    if (/^\d{1,2}$/.test(parts[i])) nums.push(parts[i]);
    else break;
  }
  const cap = family.charAt(0).toUpperCase() + family.slice(1);
  return nums.length > 0 ? `${cap} ${nums.join(".")}` : cap;
}

const CLAUDE_CREDENTIALS_PATH = "/root/.claude/.credentials.json";
const CLAUDE_OAUTH_TOKEN_URL = "https://platform.claude.com/v1/oauth/token";
const CLAUDE_OAUTH_CLIENT_ID = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const OAUTH_REFRESH_MARGIN_MS = 5 * 60 * 1000;
let oauthRefreshInFlight = null;

function readClaudeOauthCredentials() {
  const creds = readJsonFileSafe(CLAUDE_CREDENTIALS_PATH, null);
  const oauth = creds && creds.claudeAiOauth;
  return oauth && typeof oauth === "object" ? oauth : null;
}

function readClaudeOauthToken() {
  const oauth = readClaudeOauthCredentials();
  if (oauth && typeof oauth.accessToken === "string" && oauth.accessToken.trim()) {
    return oauth.accessToken.trim();
  }
  return "";
}

function shouldRefreshOauthToken(oauth, nowMs = Date.now(), forceRefresh = false) {
  if (!oauth || typeof oauth !== "object") return false;
  const hasRefresh = typeof oauth.refreshToken === "string" && oauth.refreshToken.trim().length > 0;
  if (!hasRefresh) return false;
  if (forceRefresh) return true;
  const hasAccess = typeof oauth.accessToken === "string" && oauth.accessToken.trim().length > 0;
  if (!hasAccess) return true;
  const expiresAt = Number(oauth.expiresAt);
  if (Number.isFinite(expiresAt) && expiresAt > 0) {
    return expiresAt <= nowMs + OAUTH_REFRESH_MARGIN_MS;
  }
  return false;
}

function buildOauthRefreshPayload(oauth) {
  const payload = {
    grant_type: "refresh_token",
    refresh_token: String(oauth.refreshToken || "").trim(),
    client_id: CLAUDE_OAUTH_CLIENT_ID,
  };
  if (Array.isArray(oauth.scopes)) {
    const joined = oauth.scopes
      .map((s) => String(s || "").trim())
      .filter(Boolean)
      .join(" ");
    if (joined) payload.scope = joined;
  }
  return payload;
}

function writeClaudeOauthCredentialsAtomic(updatedOauth) {
  const current = readJsonFileSafe(CLAUDE_CREDENTIALS_PATH, {});
  const next = current && typeof current === "object" ? { ...current } : {};
  next.claudeAiOauth = updatedOauth;
  const dir = path.dirname(CLAUDE_CREDENTIALS_PATH);
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  const tmpPath = `${CLAUDE_CREDENTIALS_PATH}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmpPath, `${JSON.stringify(next, null, 2)}\n`, { mode: 0o600 });
  fs.renameSync(tmpPath, CLAUDE_CREDENTIALS_PATH);
}

function postJsonHttp(urlStr, headers, bodyObj, timeoutMs = 12000, maxBytes = MAX_HTTP_RESPONSE_BYTES) {
  return new Promise((resolve, reject) => {
    let settled = false;
    let deadlineTimer = null;
    const done = (err, value) => {
      if (settled) return;
      settled = true;
      if (deadlineTimer) {
        clearTimeout(deadlineTimer);
        deadlineTimer = null;
      }
      if (err) reject(err);
      else resolve(value);
    };

    let u;
    try {
      u = new URL(urlStr);
    } catch (err) {
      return done(err);
    }
    const payload = Buffer.from(JSON.stringify(bodyObj), "utf8");
    const mod = u.protocol === "https:" ? require("https") : http;
    const req = mod.request(
      u,
      {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Accept: "application/json",
          "Content-Length": payload.length,
          ...headers,
        },
        timeout: timeoutMs,
      },
      (resp) => {
        const chunks = [];
        let totalBytes = 0;
        resp.on("data", (c) => {
          totalBytes += c.length;
          if (totalBytes > maxBytes) {
            const err = new Error(`HTTP response exceeded ${maxBytes} bytes`);
            resp.destroy(err);
            req.destroy(err);
            done(err);
            return;
          }
          chunks.push(c);
        });
        resp.on("error", (err) => done(err));
        resp.on("end", () => {
          if (settled) return;
          const text = Buffer.concat(chunks).toString("utf8");
          if (resp.statusCode >= 200 && resp.statusCode < 300) {
            try {
              done(null, JSON.parse(text));
            } catch (e) {
              done(e);
            }
          } else {
            const err = new Error(`HTTP ${resp.statusCode}`);
            err.statusCode = resp.statusCode;
            done(err);
          }
        });
      },
    );
    deadlineTimer = setTimeout(() => {
      const err = new Error("timeout");
      req.destroy(err);
      done(err);
    }, timeoutMs);
    if (typeof deadlineTimer.unref === "function") deadlineTimer.unref();

    req.on("timeout", () => {
      const err = new Error("timeout");
      req.destroy(err);
      done(err);
    });
    req.on("error", (err) => done(err));
    req.end(payload);
  });
}

async function ensureFreshOauthToken(forceRefresh = false) {
  const oauth = readClaudeOauthCredentials();
  if (!oauth) return "";
  const existingToken =
    typeof oauth.accessToken === "string" && oauth.accessToken.trim()
      ? oauth.accessToken.trim()
      : "";
  if (!shouldRefreshOauthToken(oauth, Date.now(), forceRefresh)) {
    return existingToken;
  }

  if (oauthRefreshInFlight) {
    try {
      const refreshed = await oauthRefreshInFlight;
      if (refreshed) return refreshed;
    } catch {
      // Fall through to current token
    }
    return readClaudeOauthToken() || existingToken;
  }

  oauthRefreshInFlight = (async () => {
    try {
      const data = await postJsonHttp(
        CLAUDE_OAUTH_TOKEN_URL,
        { "User-Agent": "claude-code" },
        buildOauthRefreshPayload(oauth),
        12000,
      );
      const nextAccess =
        data && typeof data.access_token === "string" ? data.access_token.trim() : "";
      if (!nextAccess) return existingToken;
      const nextRefresh =
        data && typeof data.refresh_token === "string" && data.refresh_token.trim()
          ? data.refresh_token.trim()
          : oauth.refreshToken;
      const expiresInSec = Number(data && data.expires_in);
      const nextExpiresAt =
        Number.isFinite(expiresInSec) && expiresInSec > 0
          ? Date.now() + expiresInSec * 1000
          : oauth.expiresAt;
      const nextScopes =
        data && typeof data.scope === "string" && data.scope.trim()
          ? data.scope.trim().split(/\s+/).filter(Boolean)
          : oauth.scopes;
      const updatedOauth = {
        ...oauth,
        accessToken: nextAccess,
        refreshToken: nextRefresh,
        expiresAt: nextExpiresAt,
        ...(nextScopes ? { scopes: nextScopes } : {}),
      };
      try {
        writeClaudeOauthCredentialsAtomic(updatedOauth);
      } catch {
        // Non-fatal: still return the freshly acquired token for this request
      }
      return nextAccess;
    } catch {
      return existingToken;
    }
  })().finally(() => {
    oauthRefreshInFlight = null;
  });

  return oauthRefreshInFlight;
}

function fetchJsonHttp(urlStr, headers, timeoutMs = 8000, maxBytes = MAX_HTTP_RESPONSE_BYTES) {
  return new Promise((resolve, reject) => {
    let settled = false;
    let deadlineTimer = null;
    const done = (err, value) => {
      if (settled) return;
      settled = true;
      if (deadlineTimer) {
        clearTimeout(deadlineTimer);
        deadlineTimer = null;
      }
      if (err) reject(err);
      else resolve(value);
    };

    let u;
    try {
      u = new URL(urlStr);
    } catch (err) {
      return done(err);
    }
    const mod = u.protocol === "https:" ? require("https") : http;
    const req = mod.request(
      u,
      { method: "GET", headers, timeout: timeoutMs },
      (resp) => {
        const chunks = [];
        let totalBytes = 0;
        resp.on("data", (c) => {
          totalBytes += c.length;
          if (totalBytes > maxBytes) {
            const err = new Error(`HTTP response exceeded ${maxBytes} bytes`);
            resp.destroy(err);
            req.destroy(err);
            done(err);
            return;
          }
          chunks.push(c);
        });
        resp.on("error", (err) => done(err));
        resp.on("end", () => {
          if (settled) return;
          const text = Buffer.concat(chunks).toString("utf8");
          if (resp.statusCode >= 200 && resp.statusCode < 300) {
            try {
              done(null, JSON.parse(text));
            } catch (e) {
              done(e);
            }
          } else {
            const err = new Error(`HTTP ${resp.statusCode}`);
            err.statusCode = resp.statusCode;
            done(err);
          }
        });
      },
    );
    deadlineTimer = setTimeout(() => {
      const err = new Error("timeout");
      req.destroy(err);
      done(err);
    }, timeoutMs);
    if (typeof deadlineTimer.unref === "function") deadlineTimer.unref();

    req.on("timeout", () => {
      const err = new Error("timeout");
      req.destroy(err);
      done(err);
    });
    req.on("error", (err) => done(err));
    req.end();
  });
}

async function listAvailableModels() {
  const env = statusMod.loadRuntimeEnv();
  const baseUrl = String(env.ANTHROPIC_BASE_URL || "https://api.anthropic.com").replace(/\/+$/, "");
  const apiKey = String(env.ANTHROPIC_API_KEY || "").trim();
  let oauthToken = apiKey ? "" : await ensureFreshOauthToken(false);

  let apiModels = [];
  let source = "default";

  const makeHeaders = (token) => {
    const h = {
      "anthropic-version": "2023-06-01",
      Accept: "application/json",
    };
    if (apiKey) {
      h["x-api-key"] = apiKey;
    } else if (token) {
      h.Authorization = `Bearer ${token}`;
      h["anthropic-beta"] = "oauth-2025-04-20";
    }
    return h;
  };

  if (apiKey || oauthToken) {
    let data = null;
    try {
      data = await fetchJsonHttp(`${baseUrl}/v1/models?limit=100`, makeHeaders(oauthToken), 7000);
    } catch (err) {
      if (!apiKey && err && err.statusCode === 401) {
        const refreshed = await ensureFreshOauthToken(true);
        if (refreshed && refreshed !== oauthToken) {
          oauthToken = refreshed;
          try {
            data = await fetchJsonHttp(`${baseUrl}/v1/models?limit=100`, makeHeaders(oauthToken), 7000);
          } catch {
            // Fall through to curated defaults
          }
        }
      }
    }
    if (data && Array.isArray(data.data)) {
      apiModels = data.data
        .map((item) => {
          const id = String(item.id || "").trim();
          if (!id) return null;
          const rawDisplay =
            typeof item.display_name === "string" && item.display_name.trim()
              ? item.display_name.replace(/^Claude\s+/i, "").trim()
              : formatClaudeModelLabel(id);
          const familyMatch = id.toLowerCase().match(/^claude-([a-z]+)/);
          return {
            id,
            label: rawDisplay || formatClaudeModelLabel(id),
            family: familyMatch ? familyMatch[1] : "other",
          };
        })
        .filter(Boolean);
      if (apiModels.length > 0) source = "api";
    }
  }

  if (apiModels.length > 0) {
    // Promote newest model per family (opus, sonnet, fable, haiku) as primary, rest in "more"
    const seenPrimaryFamily = new Set();
    const primary = [];
    const more = [];
    const familyOrder = ["opus", "sonnet", "fable", "haiku"];
    for (const fam of familyOrder) {
      const match = apiModels.find((m) => m.family === fam);
      if (match) {
        seenPrimaryFamily.add(match.id);
        primary.push({ ...match, primary: true });
      }
    }
    for (const m of apiModels) {
      if (!seenPrimaryFamily.has(m.id)) {
        more.push({ ...m, primary: false });
      }
    }
    for (const alias of DEFAULT_CLAUDE_MODELS.slice(0, 4)) {
      more.push({ ...alias, primary: false });
    }
    return { source, models: [...primary, ...more] };
  }

  // Fallback when API /v1/models is unavailable: show versioned primary + aliases in more
  return {
    source,
    models: [
      { id: "opus", label: "Opus 5.6", family: "opus", primary: true },
      { id: "sonnet", label: "Sonnet 5.6", family: "sonnet", primary: true },
      { id: "fable", label: "Fable 5.2", family: "fable", primary: true },
      { id: "haiku", label: "Haiku 5.5", family: "haiku", primary: true },
      ...DEFAULT_CLAUDE_MODELS.slice(4),
    ],
  };
}

function normalizeUsageWindow(win) {
  if (!win || typeof win !== "object") return null;
  const rawUtil = Number(win.utilization);
  const utilization = Number.isFinite(rawUtil)
    ? Math.max(0, Math.min(100, Math.round(rawUtil)))
    : 0;
  const resetsAt =
    typeof win.resets_at === "string" && win.resets_at.trim()
      ? win.resets_at.trim()
      : null;
  return { utilization, resets_at: resetsAt };
}

async function fetchAccountUsage(force = false) {
  const now = Date.now();
  if (!force && cachedUsage && now - cachedUsageAt < 30000) {
    return cachedUsage;
  }
  let oauthToken = await ensureFreshOauthToken(false);
  if (!oauthToken) {
    return {
      available: false,
      error: "当前账号未使用 claude.ai OAuth 登录，暂无方案额度统计",
      fetched_at_ms: now,
    };
  }
  const env = statusMod.loadRuntimeEnv();
  const baseUrl = String(env.ANTHROPIC_BASE_URL || "https://api.anthropic.com").replace(/\/+$/, "");
  const makeHeaders = (token) => ({
    Authorization: `Bearer ${token}`,
    "anthropic-beta": "oauth-2025-04-20",
    "anthropic-version": "2023-06-01",
    Accept: "application/json",
    "User-Agent": "claude-code",
  });
  try {
    let data;
    try {
      data = await fetchJsonHttp(`${baseUrl}/api/oauth/usage`, makeHeaders(oauthToken), 8000);
    } catch (err) {
      if (err && err.statusCode === 401) {
        const refreshed = await ensureFreshOauthToken(true);
        if (refreshed && refreshed !== oauthToken) {
          oauthToken = refreshed;
          data = await fetchJsonHttp(`${baseUrl}/api/oauth/usage`, makeHeaders(oauthToken), 8000);
        } else {
          throw err;
        }
      } else {
        throw err;
      }
    }
    const result = {
      available: true,
      five_hour: normalizeUsageWindow(data && data.five_hour),
      seven_day: normalizeUsageWindow(data && data.seven_day),
      seven_day_opus: normalizeUsageWindow(data && data.seven_day_opus),
      seven_day_sonnet: normalizeUsageWindow(data && data.seven_day_sonnet),
      fetched_at_ms: now,
    };
    cachedUsage = result;
    cachedUsageAt = now;
    return result;
  } catch (err) {
    return {
      available: false,
      error: `获取账号额度失败: ${err && err.message ? err.message : String(err)}`,
      fetched_at_ms: now,
    };
  }
}

const inFlightContextRequests = new Map();

function runSilentContextProbe({ sessionId, cwd, model, autoCompactWindow }) {
  const key = `${sessionId}::${model || "auto"}::${autoCompactWindow ?? 0}`;
  const existing = inFlightContextRequests.get(key);
  if (existing) return existing;

  const promise = new Promise((resolve, reject) => {
    const env = statusMod.loadRuntimeEnv();
    const compactArgs = compactSettingsArgs(autoCompactWindow);
    if (!compactArgs || !applyCompactWindowEnv(env, autoCompactWindow)) {
      return reject(new Error("invalid auto compact window"));
    }
    const args = [
      "-p",
      "--output-format",
      "stream-json",
      "--verbose",
      ...compactArgs,
      "--resume",
      sessionId,
    ];
    if (typeof model === "string" && model.trim() && model !== "auto") {
      const m = model.trim();
      if (m.startsWith("-") || /[\r\n\0]/.test(m)) {
        return reject(new Error("invalid model"));
      }
      args.push("--model", m);
    }

    const child = spawn("claude", args, { cwd, env, detached: true });
    let settled = false;
    let stdoutBuf = "";
    let contextUsage = null;
    let rawText = null;
    let stderrText = "";
    const stdoutDec = new StringDecoder("utf8");
    const stderrDec = new StringDecoder("utf8");

    const finish = (err, val) => {
      if (settled) return;
      settled = true;
      clearTimeout(timeoutTimer);
      if (err) reject(err);
      else resolve(val);
    };

    const killChild = () => {
      try {
        process.kill(-child.pid, "SIGTERM");
      } catch {
        try {
          child.kill("SIGTERM");
        } catch {
          // Ignore
        }
      }
      const hard = setTimeout(() => {
        try {
          process.kill(-child.pid, "SIGKILL");
        } catch {
          try {
            child.kill("SIGKILL");
          } catch {
            // Ignore
          }
        }
      }, 1500);
      if (typeof hard.unref === "function") hard.unref();
    };

    const timeoutTimer = setTimeout(() => {
      killChild();
      finish(new Error("获取上下文明细超时"));
    }, 18000);
    if (typeof timeoutTimer.unref === "function") timeoutTimer.unref();

    const processLine = (line) => {
      const trimmed = line.trim();
      if (!trimmed) return;
      let ev;
      try {
        ev = JSON.parse(trimmed);
      } catch {
        return;
      }
      if (ev.type === "assistant" && !ev.parent_tool_use_id) {
        if (ev.context_usage && typeof ev.context_usage === "object") {
          contextUsage = ev.context_usage;
        }
        const blocks = Array.isArray(ev.message?.content) ? ev.message.content : [];
        const text = blocks
          .filter((b) => b && b.type === "text" && typeof b.text === "string")
          .map((b) => b.text)
          .join("\n")
          .trim();
        if (text) rawText = text;
      } else if (ev.type === "user" && typeof ev.message?.content === "string") {
        const text = ev.message.content.trim();
        if (text.includes("<local-command-stdout>")) {
          rawText = text;
        }
      }
    };

    if (child.stdin) {
      child.stdin.on("error", () => {});
      try {
        child.stdin.end("/context");
      } catch {
        // Ignore
      }
    }
    if (child.stdout) {
      child.stdout.on("data", (chunk) => {
        stdoutBuf += stdoutDec.write(chunk);
        let nl = stdoutBuf.indexOf("\n");
        while (nl !== -1) {
          processLine(stdoutBuf.slice(0, nl));
          stdoutBuf = stdoutBuf.slice(nl + 1);
          nl = stdoutBuf.indexOf("\n");
        }
      });
    }
    if (child.stderr) {
      child.stderr.on("data", (chunk) => {
        if (stderrText.length < 4096) {
          stderrText += stderrDec.write(chunk);
        }
      });
    }
    child.on("error", (err) => finish(err));
    child.on("close", (code) => {
      stdoutBuf += stdoutDec.end();
      if (stdoutBuf.trim()) processLine(stdoutBuf);
      if (contextUsage || rawText) {
        finish(null, { ok: true, context_usage: contextUsage, raw_text: rawText });
      } else {
        finish(
          new Error(
            stripAnsi(stderrText).trim() || `获取上下文明细失败（退出码 ${code ?? -1}）`,
          ),
        );
      }
    });
  }).finally(() => {
    inFlightContextRequests.delete(key);
  });

  inFlightContextRequests.set(key, promise);
  return promise;
}

async function handleContextUsage(req, res) {
  const body = await readJsonBody(req);
  const sessionId = typeof body.session_id === "string" ? body.session_id.trim() : "";
  if (!sessionId) return sendJson(res, 400, { error: "missing session_id" });
  const transcript = sessionsMod.loadSessionTranscript(sessionId);
  if (!transcript) return sendJson(res, 404, { error: "找不到对应会话" });
  const cwdRes = resolveSafeCwd(transcript.cwd || body.cwd, { enforceMountedRoots: true });
  if (!cwdRes.ok) return sendJson(res, 409, { error: cwdRes.error });
  const result = await runSilentContextProbe({
    sessionId,
    cwd: cwdRes.cwd,
    model: body.model,
    autoCompactWindow: body.auto_compact_window,
  });
  return sendJson(res, 200, result);
}

const server = http.createServer(async (req, res) => {
  try {
    const sec = checkHttpRequestSecurity(req, AUTH_TOKEN);
    if (!sec.ok) {
      return sendJson(res, sec.status, { error: sec.error });
    }

    const parsedUrl = new URL(req.url || "/", "http://127.0.0.1");
    const pathname = parsedUrl.pathname;

    if (req.method === "POST" && pathname === "/v1/ssh") {
      const { key } = await readJsonBody(req);
      if (provisioning) return sendJson(res, 409, { error: "SSH 正在安装" });
      provisioning = true;
      try {
        return sendJson(res, 200, await setupSSH(key));
      } finally {
        provisioning = false;
      }
    }
    if (req.method === "POST" && pathname === "/v1/console/resize") {
      const { rows, cols } = await readJsonBody(req);
      if (![rows, cols].every((n) => Number.isInteger(n) && n > 0 && n <= 65535)) {
        return sendJson(res, 400, { error: "invalid terminal dimensions" });
      }
      const result = await statusMod.execFileAsync(
        "stty",
        ["-F", "/dev/hvc0", "rows", String(rows), "cols", String(cols)],
        process.env,
        3000,
      );
      return sendJson(res, result.ok ? 200 : 503, result.ok ? { ok: true } : { error: result.stderr });
    }
    if (req.method === "GET" && pathname === "/v1/metrics") {
      return sendJson(res, 200, statusMod.readGuestMetrics());
    }
    if (req.method === "GET" && pathname === "/v1/status") {
      return sendJson(res, 200, await getAgentStatus());
    }
    if (req.method === "GET" && pathname === "/v1/sessions") {
      return sendJson(res, 200, { sessions: await sessionsMod.listNativeSessions() });
    }
    if (req.method === "POST" && pathname === "/v1/sessions/delete") {
      const body = await readJsonBody(req);
      const sid = String(body.session_id || "").trim();
      if (!sid) return sendJson(res, 400, { error: "missing session_id" });
      const result = sessionsMod.deleteSession(sid);
      if (result.notFound) return sendJson(res, 404, { error: "session not found" });
      return sendJson(res, 200, result);
    }
    if (req.method === "GET" && pathname.startsWith("/v1/sessions/")) {
      const sid = decodeURIComponent(pathname.slice("/v1/sessions/".length));
      const data = sessionsMod.loadSessionTranscript(sid);
      if (!data) return sendJson(res, 404, { error: "session not found" });
      return sendJson(res, 200, data);
    }
    if (req.method === "GET" && pathname === "/v1/plugins") {
      return sendJson(res, 200, listPluginsState());
    }
    if (req.method === "GET" && pathname === "/v1/models") {
      return sendJson(res, 200, await listAvailableModels());
    }
    if (req.method === "GET" && pathname === "/v1/usage") {
      const force = parsedUrl.searchParams.get("force") === "1";
      return sendJson(res, 200, await fetchAccountUsage(force));
    }
    if (req.method === "POST" && pathname === "/v1/plugins/mcp/toggle") {
      const body = await readJsonBody(req);
      return sendJson(res, 200, toggleMcpServer(body.name, Boolean(body.enabled)));
    }
    if (req.method === "POST" && pathname === "/v1/plugins/mcp/add") {
      const body = await readJsonBody(req);
      return sendJson(res, 200, addMcpServer(body));
    }
    if (req.method === "POST" && pathname === "/v1/plugins/mcp/remove") {
      const body = await readJsonBody(req);
      return sendJson(res, 200, removeMcpServer(body.name));
    }
    if (req.method === "POST" && pathname === "/v1/plugins/cli") {
      const body = await readJsonBody(req);
      return sendJson(res, 200, await runPluginCli(body));
    }
    if (req.method === "POST" && pathname === "/v1/install-claude") {
      return await handleInstallClaude(req, res);
    }
    if (req.method === "POST" && pathname === "/v1/browser/translations") {
      return sendJson(res, 200, await installBrowserTranslationExtensions(true));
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
      try {
        runtimeState.activeLoginChild.stdin.write(`${code}\n`);
      } catch {
        return sendJson(res, 409, { error: "登录会话已结束，请重新点击登录" });
      }
      return sendJson(res, 200, { ok: true });
    }
    if (req.method === "POST" && pathname === "/v1/auth/cancel") {
      cancelActiveLogin();
      return sendJson(res, 200, { ok: true });
    }
    if (req.method === "POST" && pathname === "/v1/auth/logout") {
      return await handleAuthLogout(res);
    }
    if (req.method === "POST" && pathname === "/v1/chat/abort") {
      if (runtimeState.activeChatChild) {
        runtimeState.activeChatCancelled = true;
        if (typeof runtimeState.activeChatAbortFn === "function") {
          runtimeState.activeChatAbortFn();
        } else {
          signalProcessGroup(runtimeState.activeChatChild, "SIGINT");
        }
      }
      return sendJson(res, 200, { ok: true });
    }
    if (req.method === "POST" && pathname === "/v1/context") {
      return await handleContextUsage(req, res);
    }
    if (req.method === "POST" && pathname === "/v1/chat/stream") {
      return await handleChatStream(req, res);
    }
    return sendJson(res, 404, { error: "not found" });
  } catch (err) {
    if (!res.headersSent) {
      return sendJson(res, 500, { error: err && err.message ? err.message : String(err) });
    }
    if (!res.writableEnded) {
      res.end();
    }
  }
});

server.on("error", (err) => {
  console.error("[claudaddy-agent-daemon] server error:", err);
});

server.on("upgrade", (req, socket, head) => {
  if (
    req.headers.origin !== undefined ||
    !timingSafeBearerMatch(req.headers.authorization || "", AUTH_TOKEN) ||
    req.url !== "/v1/ssh" ||
    (head && head.length)
  ) {
    return socket.destroy();
  }
  socket.write("HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: ssh\r\n\r\n");
  const child = spawn("/usr/sbin/sshd", ["-i", "-f", "/run/cd-ssh"], {
    stdio: ["pipe", "pipe", "inherit"],
  });
  socket.on("error", () => socket.destroy());
  child.on("error", () => socket.destroy());
  if (child.stdin) child.stdin.on("error", () => socket.destroy());
  if (child.stdout) child.stdout.on("error", () => socket.destroy());
  socket.on("close", () => {
    try {
      child.kill("SIGTERM");
    } catch {
      // Ignore
    }
  });
  socket.pipe(child.stdin);
  child.stdout.pipe(socket);
});

if (require.main === module) {
  statusMod.initCpuSample();
  statusMod.ensureOpenUrlScript();
  shared.ensureSharedClaudeMounted();
  shared.syncGuestClaudeLinks();
  server.listen(BIND_PORT, BIND_HOST, () => {
    console.log(`[claudaddy-agent-daemon] listening on http://${BIND_HOST}:${BIND_PORT}`);
    if (shared.isSharedClaudeWritable()) {
      shared.seedSharedClaudeFromLocalAsync();
    }
  });
}

module.exports = {
  compactSettingsArgs,
  applyCompactWindowEnv,
  shouldRefreshOauthToken,
  buildOauthRefreshPayload,
  loadAuthToken,
  isAuthTokenConfigured,
  timingSafeBearerMatch,
  checkHttpRequestSecurity,
  resolveSafeCwd,
  resolveChatCwd,
  readJsonFileStrict,
  toggleMcpServer,
  addMcpServer,
  removeMcpServer,
  runPluginCli,
  fetchJsonHttp,
};
