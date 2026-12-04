"use strict";

const fs = require("fs");
const os = require("os");
const path = require("path");
const { execFile } = require("child_process");

const shared = require("./shared-claude");

const CLAUDE_JSON_PATH = "/root/.claude.json";
const OAUTH_URL_FILE = "/tmp/claudaddy-oauth-url.txt";
const OPEN_URL_SCRIPT = "/usr/local/sbin/claudaddy-open-url.sh";

let cachedVersionKey = "";
let cachedVersionVal = null;
let cachedAuthKey = "";
let cachedAuthVal = null;
let prevCpuSample = null;
let lastCpuPercent = 0.0;

function invalidateVersionCache() {
  cachedVersionKey = "";
  cachedVersionVal = null;
}

function invalidateAuthCache() {
  cachedAuthKey = "";
  cachedAuthVal = null;
}

shared.setOnWrapperUpdated(invalidateVersionCache);

function readProcStatCpu() {
  try {
    const firstLine = fs.readFileSync("/proc/stat", "utf8").split("\n")[0] || "";
    const parts = firstLine.trim().split(/\s+/).slice(1).map(Number);
    if (parts.length < 4 || parts.some((n) => Number.isNaN(n))) return null;
    const idle = (parts[3] || 0) + (parts[4] || 0);
    const total = parts.reduce((acc, v) => acc + v, 0);
    return { total, idle };
  } catch {
    return null;
  }
}

function initCpuSample() {
  prevCpuSample = readProcStatCpu();
}

function readGuestMetrics() {
  const cur = readProcStatCpu();
  if (cur) {
    if (prevCpuSample && cur.total > prevCpuSample.total) {
      const dTotal = cur.total - prevCpuSample.total;
      const dIdle = Math.max(0, cur.idle - prevCpuSample.idle);
      const pct = ((dTotal - dIdle) / dTotal) * 100;
      lastCpuPercent = Math.round(Math.max(0, Math.min(100, pct)) * 10) / 10;
    }
    prevCpuSample = cur;
  }

  let memTotalKb = 0;
  let memAvailKb = 0;
  let memFreeKb = 0;
  let buffersKb = 0;
  let cachedKb = 0;
  try {
    const raw = fs.readFileSync("/proc/meminfo", "utf8");
    for (const line of raw.split("\n")) {
      const m = line.match(/^([A-Za-z0-9_()]+):\s+(\d+)/);
      if (!m) continue;
      const val = Number(m[2]);
      if (m[1] === "MemTotal") memTotalKb = val;
      else if (m[1] === "MemAvailable") memAvailKb = val;
      else if (m[1] === "MemFree") memFreeKb = val;
      else if (m[1] === "Buffers") buffersKb = val;
      else if (m[1] === "Cached") cachedKb = val;
    }
  } catch {
    // Fallback to os.totalmem/freemem
  }

  let memoryTotalMb = Math.round(os.totalmem() / (1024 * 1024));
  let memoryUsedMb = Math.max(0, Math.round((os.totalmem() - os.freemem()) / (1024 * 1024)));
  if (memTotalKb > 0) {
    const avail = memAvailKb > 0 ? memAvailKb : memFreeKb + buffersKb + cachedKb;
    memoryTotalMb = Math.round(memTotalKb / 1024);
    memoryUsedMb = Math.max(0, Math.round((memTotalKb - avail) / 1024));
  }

  const vcpuCount = os.cpus().length || 1;
  const load1m = Math.round((os.loadavg()[0] || 0) * 100) / 100;
  return {
    cpu_percent: lastCpuPercent,
    memory_used_mb: memoryUsedMb,
    memory_total_mb: memoryTotalMb,
    vcpu_count: vcpuCount,
    load_1m: load1m,
  };
}

function loadRuntimeEnv() {
  const env = {
    ...process.env,
    HOME: "/root",
    USER: "root",
    PATH: "/opt/claudaddy-claude/bin:/usr/local/bin:/usr/bin:/bin",
    NO_COLOR: "1",
    CI: "false",
  };
  try {
    const raw = fs.readFileSync("/run/claudaddy-config/env.sh", "utf8");
    for (const line of raw.split("\n")) {
      const m = line.match(/^export\s+([A-Z0-9_]+)=(.*)$/);
      if (!m) continue;
      const key = m[1];
      let val = m[2].trim();
      if (
        (val.startsWith("'") && val.endsWith("'")) ||
        (val.startsWith('"') && val.endsWith('"'))
      ) {
        val = val.slice(1, -1).replace(/'\\''/g, "'");
      }
      env[key] = val;
    }
  } catch {
    // Fallback to inherited process.env
  }
  if (!String(env.PATH || "").includes(shared.SHARED_CLAUDE_BIN_DIR)) {
    env.PATH = `${shared.SHARED_CLAUDE_BIN_DIR}:${env.PATH || "/usr/local/bin:/usr/bin:/bin"}`;
  }
  return env;
}

function ensureOpenUrlScript() {
  try {
    const body = `#!/usr/bin/env bash\nprintf '%s\\n' "$1" > ${OAUTH_URL_FILE}\n`;
    fs.writeFileSync(OPEN_URL_SCRIPT, body, { mode: 0o755 });
  } catch {
    // Non-fatal
  }
}

function execFileAsync(bin, args, env, timeoutMs = 6000) {
  return new Promise((resolve) => {
    execFile(
      bin,
      args,
      { env, timeout: timeoutMs, maxBuffer: 1024 * 1024 },
      (err, stdout, stderr) => {
        resolve({
          ok: !err,
          code: err && typeof err.code === "number" ? err.code : err ? 1 : 0,
          stdout: String(stdout || ""),
          stderr: String(stderr || ""),
        });
      },
    );
  });
}

function listWorkspaceProjects() {
  const projects = [];
  try {
    const entries = fs.readdirSync("/workspace", { withFileTypes: true });
    for (const ent of entries) {
      if (ent.isDirectory() && !ent.name.startsWith(".")) {
        projects.push({
          name: ent.name,
          guest_path: path.join("/workspace", ent.name),
        });
      }
    }
  } catch {
    // /workspace empty or not mounted
  }
  return projects;
}

function statStamp(p) {
  try {
    const s = fs.statSync(p);
    return `${s.size}:${Math.floor(s.mtimeMs)}`;
  } catch {
    return "missing";
  }
}

/**
 * Single-flight status coalescer.
 * Compares against the ACTUAL stored `tracked` promise (returned by `.finally(...)`)
 * so `inFlightStatusPromise` is reliably cleared once the in-flight request settles.
 */
function createSingleFlightStatusReader(readerFn) {
  let inFlightStatusPromise = null;
  return async function getStatus(forceRefresh = false) {
    if (!forceRefresh && inFlightStatusPromise) {
      return inFlightStatusPromise;
    }
    const run = Promise.resolve().then(() => readerFn(forceRefresh));
    if (!forceRefresh) {
      let tracked;
      tracked = run.finally(() => {
        if (inFlightStatusPromise === tracked) {
          inFlightStatusPromise = null;
        }
      });
      inFlightStatusPromise = tracked;
      return tracked;
    }
    return run;
  };
}

function createAgentStatusReader(getRuntimeFlags) {
  return createSingleFlightStatusReader(async (forceRefresh = false) => {
    shared.ensureSharedClaudeMounted();
    shared.syncGuestClaudeLinks();
    if (!fs.existsSync(shared.SHARED_CLAUDE_BIN)) {
      shared.seedSharedClaudeFromLocalAsync();
    }

    const env = loadRuntimeEnv();
    const verKey = `${statStamp(shared.SHARED_CLAUDE_BIN)}|${statStamp("/usr/local/bin/claude")}`;
    let claudeInstalled = false;
    let claudeVersion = null;

    if (!forceRefresh && cachedVersionKey === verKey && cachedVersionVal !== null) {
      claudeInstalled = cachedVersionVal.installed;
      claudeVersion = cachedVersionVal.version;
    } else {
      const verRes = await execFileAsync("claude", ["--version"], env, 6000);
      claudeInstalled = verRes.ok && verRes.stdout.trim().length > 0;
      claudeVersion = claudeInstalled ? verRes.stdout.trim().split("\n")[0] : null;
      if (claudeInstalled || (!shared.isSeedingClaude() && !shared.isSharedInstallLocked())) {
        cachedVersionKey = verKey;
        cachedVersionVal = { installed: claudeInstalled, version: claudeVersion };
      }
    }

    let loggedIn = false;
    let authConfirmed = false;
    let authMethod = null;
    let accountEmail = null;
    let accountName = null;
    let subscriptionType = null;

    if (claudeInstalled) {
      const authKey = `${verKey}|${statStamp("/root/.claude/.credentials.json")}|${statStamp(CLAUDE_JSON_PATH)}`;
      if (!forceRefresh && cachedAuthKey === authKey && cachedAuthVal !== null) {
        ({ loggedIn, authConfirmed, authMethod, accountEmail, accountName, subscriptionType } = cachedAuthVal);
      } else {
        const authRes = await execFileAsync("claude", ["auth", "status"], env, 6000);
        const combined = `${authRes.stdout}\n${authRes.stderr}`.trim();
        try {
          const jsonStart = combined.indexOf("{");
          if (jsonStart >= 0) {
            const parsed = JSON.parse(combined.slice(jsonStart));
            authConfirmed = typeof parsed.loggedIn === "boolean";
            loggedIn = parsed.loggedIn === true;
            authMethod = parsed.authMethod || null;
            accountEmail = parsed.email || parsed.accountEmail || null;
            accountName = parsed.displayName || parsed.orgName || null;
            subscriptionType =
              parsed.subscriptionType || parsed.billingType || parsed.plan || null;
          }
        } catch {
          loggedIn = authRes.ok;
        }
        cachedAuthKey = authKey;
        cachedAuthVal = {
          loggedIn,
          authConfirmed,
          authMethod,
          accountEmail,
          accountName,
          subscriptionType,
        };
      }
    }

    try {
      const cfg = JSON.parse(fs.readFileSync(CLAUDE_JSON_PATH, "utf8"));
      const acct = cfg && cfg.oauthAccount;
      if (acct && typeof acct === "object") {
        if (!accountEmail && acct.emailAddress) accountEmail = acct.emailAddress;
        if (!accountName && acct.displayName) accountName = acct.displayName;
        if (!subscriptionType && acct.billingType) subscriptionType = acct.billingType;
        if (!subscriptionType && acct.organizationName) subscriptionType = acct.organizationName;
        if (!loggedIn && acct.accountUuid && fs.existsSync("/root/.claude/.credentials.json")) {
          loggedIn = true;
          authMethod = authMethod || "claude.ai";
        }
      }
    } catch {
      // Ignore missing /root/.claude.json
    }

    const flags = getRuntimeFlags();
    return {
      claude_installed: claudeInstalled,
      claude_version: claudeVersion,
      logged_in: loggedIn,
      auth_confirmed: authConfirmed,
      auth_method: authMethod,
      account_email: accountEmail,
      account_name: accountName,
      subscription_type: subscriptionType,
      projects: listWorkspaceProjects(),
      installing_claude:
        flags.installingClaude || shared.isSeedingClaude() || shared.isSharedInstallLocked(),
      login_in_progress: flags.loginInProgress,
      active_chat: flags.activeChat,
    };
  });
}

module.exports = {
  CLAUDE_JSON_PATH,
  OAUTH_URL_FILE,
  OPEN_URL_SCRIPT,
  initCpuSample,
  readGuestMetrics,
  loadRuntimeEnv,
  ensureOpenUrlScript,
  execFileAsync,
  listWorkspaceProjects,
  statStamp,
  invalidateVersionCache,
  invalidateAuthCache,
  createSingleFlightStatusReader,
  createAgentStatusReader,
};
