"use strict";

const fs = require("fs");
const os = require("os");
const path = require("path");
const { execFile, execFileSync } = require("child_process");

const shared = require("./shared-claude");

const CLAUDE_JSON_PATH = "/root/.claude.json";
const OAUTH_URL_DIR = "/run/claudaddy-oauth";
const OPEN_URL_SCRIPT = "/usr/local/sbin/claudaddy-open-url.sh";
const SAFE_LOCALE_RE = /^[A-Za-z0-9_.-]{1,64}$/;
const DEFAULT_PATH = "/usr/local/bin:/usr/bin:/bin";

let cachedVersionKey = "";
let cachedVersionVal = null;
let cachedAuthKey = "";
let cachedAuthVal = null;
let prevCpuSample = null;
let lastCpuPercent = 0.0;
let cachedInstalledLocales = null;

function invalidateVersionCache() {
  cachedVersionKey = "";
  cachedVersionVal = null;
}

function invalidateAuthCache() {
  cachedAuthKey = "";
  cachedAuthVal = null;
}

shared.setOnWrapperUpdated(invalidateVersionCache);

function getInstalledLocales() {
  if (cachedInstalledLocales !== null) return cachedInstalledLocales;
  try {
    const out = execFileSync("locale", ["-a"], { encoding: "utf8", timeout: 2000 });
    cachedInstalledLocales = new Set(
      out
        .split(/\r?\n/)
        .map((s) => s.trim().toLowerCase())
        .filter(Boolean),
    );
  } catch {
    cachedInstalledLocales = new Set(["c.utf8", "c.utf-8", "c", "posix"]);
  }
  return cachedInstalledLocales;
}

function resolveSafeLocale(requested, installedLocales = null) {
  const installed = installedLocales || getInstalledLocales();
  const candidate = typeof requested === "string" ? requested.trim() : "";
  if (candidate && SAFE_LOCALE_RE.test(candidate)) {
    const lower = candidate.toLowerCase();
    const norm = lower.replace(/\.utf-8$/, ".utf8");
    if (installed.has(lower) || installed.has(norm)) {
      return candidate;
    }
  }
  if (installed.has("en_us.utf8") || installed.has("en_us.utf-8")) {
    return "en_US.UTF-8";
  }
  return "C.UTF-8";
}

function sanitizePathEnv(rawPath) {
  const parts = String(rawPath || "")
    .split(":")
    .map((p) => p.trim())
    .filter((p) => p && p !== shared.SHARED_CLAUDE_BIN_DIR);
  const out = [];
  for (const base of ["/usr/local/bin", "/usr/bin", "/bin"]) {
    if (!out.includes(base)) out.push(base);
  }
  for (const p of parts) {
    if (!out.includes(p)) out.push(p);
  }
  return out.join(":");
}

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

function loadRuntimeEnv(envFilePath = "/run/claudaddy-config/env.sh") {
  const env = {
    ...process.env,
    HOME: "/root",
    USER: "root",
    PATH: DEFAULT_PATH,
    NO_COLOR: "1",
    CI: "false",
  };
  delete env.CLAUDADDY_AGENT_TOKEN;

  try {
    const raw = fs.readFileSync(envFilePath, "utf8");
    for (const line of raw.split("\n")) {
      const m = line.match(/^export\s+([A-Z0-9_]+)=(.*)$/);
      if (!m) continue;
      const key = m[1];
      if (key === "CLAUDADDY_AGENT_TOKEN") continue;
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

  // Never expose agent token to child processes and never prepend /opt/claudaddy-claude/bin.
  delete env.CLAUDADDY_AGENT_TOKEN;
  env.PATH = sanitizePathEnv(env.PATH);

  // Preserve validated LANG / LC_ALL safely so CLI commands do not emit locale warnings.
  const safeLang = resolveSafeLocale(env.LANG || env.LC_ALL);
  env.LANG = safeLang;
  env.LC_ALL = resolveSafeLocale(env.LC_ALL || safeLang);
  return env;
}

// Official Claude Code opt-outs. Keep unrelated Guest processes on loadRuntimeEnv.
const DEFAULT_OPTOUTS = [
  "DISABLE_TELEMETRY", "DISABLE_ERROR_REPORTING", "CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY",
  "DISABLE_FEEDBACK_COMMAND", "DISABLE_BUG_COMMAND",
];
const STRICT = "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC";
const PRIVACY_KEYS = [...DEFAULT_OPTOUTS, STRICT];
function loadClaudeEnv(envFilePath = "/run/claudaddy-config/env.sh") {
  const runtime = loadRuntimeEnv(envFilePath);
  const env = {};
  for (const key of ["HOME", "USER", "PATH", "LANG", "LC_ALL", "TZ", "TERM", "NO_COLOR", "CI",
      "ANTHROPIC_BASE_URL", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "SSL_CERT_FILE",
      "NODE_EXTRA_CA_CERTS", "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY"]) {
    if (runtime[key] != null) env[key] = runtime[key];
  }
  // Older images do not have a managed privacy section. Do not trust inherited flags.
  let lines = [];
  try { lines = fs.readFileSync(envFilePath, "utf8").split("\n"); }
  catch (err) { if (err.code !== "ENOENT") throw err; }
  for (const key of PRIVACY_KEYS) {
    if (lines.includes("unset " + key)) continue;
    if (key !== STRICT || lines.includes("export " + key + "=1")) env[key] = "1";
  }
  return env;
}

function writePrivateJson(file, value) {
  const temp = file + "." + require("crypto").randomUUID();
  const fd = fs.openSync(temp, "wx", 0o600);
  try {
    try {
      fs.writeFileSync(fd, JSON.stringify(value, null, 2) + "\n");
      fs.fsyncSync(fd);
    } finally {
      fs.closeSync(fd);
    }
    fs.renameSync(temp, file);
  } finally {
    fs.rmSync(temp, { force: true });
  }
}

function syncClaudePrivacy(file = "/root/.claude/settings.json", env = loadClaudeEnv()) {
  let settings = {};
  try {
    if (!fs.lstatSync(file).isFile()) throw Error("unsafe settings file");
    settings = JSON.parse(fs.readFileSync(file, "utf8"));
  } catch (err) { if (err.code !== "ENOENT") throw err; }
  const object = v => v && typeof v === "object" && !Array.isArray(v);
  if (!object(settings) || ("env" in settings && !object(settings.env))) throw Error("invalid Claude settings");
  const prev = JSON.stringify(settings);
  settings.env ??= {};
  for (const key of PRIVACY_KEYS) {
    if (env[key] === "1") settings.env[key] = "1";
    else delete settings.env[key];
  }
  if (prev === JSON.stringify(settings)) return;
  fs.mkdirSync(path.dirname(file), { recursive: true, mode: 0o700 });
  writePrivateJson(file, settings);
}

function ensureOpenUrlScript() {
  try {
    fs.mkdirSync(OAUTH_URL_DIR, { recursive: true, mode: 0o700 });
    try {
      fs.chmodSync(OAUTH_URL_DIR, 0o700);
    } catch {
      // Ignore
    }
    const body = [
      "#!/usr/bin/env bash",
      "set -euo pipefail",
      '[ -n "${CLAUDADDY_OAUTH_URL_FILE:-}" ] || exit 0',
      "umask 077",
      'printf \'%s\\n\' "${1:-}" > "${CLAUDADDY_OAUTH_URL_FILE}"',
      "",
    ].join("\n");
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

function parseAuthStatusStdout(stdout, fallbackOk = false) {
  const out = String(stdout || "").trim();
  const result = {
    loggedIn: false,
    authConfirmed: false,
    authMethod: null,
    accountEmail: null,
    accountName: null,
    subscriptionType: null,
  };
  try {
    const jsonStart = out.indexOf("{");
    const jsonEnd = out.lastIndexOf("}");
    if (jsonStart >= 0 && jsonEnd >= jsonStart) {
      const parsed = JSON.parse(out.slice(jsonStart, jsonEnd + 1));
      if (parsed && typeof parsed === "object") {
        result.authConfirmed = typeof parsed.loggedIn === "boolean";
        result.loggedIn = parsed.loggedIn === true;
        result.authMethod = parsed.authMethod || null;
        result.accountEmail = parsed.email || parsed.accountEmail || null;
        result.accountName = parsed.displayName || parsed.orgName || null;
        result.subscriptionType =
          parsed.subscriptionType || parsed.billingType || parsed.plan || null;
        return result;
      }
    }
  } catch {
    // Fall through
  }
  result.loggedIn = Boolean(fallbackOk);
  return result;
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
    if (!fs.existsSync(shared.SHARED_CLAUDE_BIN) && shared.isSharedClaudeWritable()) {
      shared.seedSharedClaudeFromLocalAsync();
    }

    const env = loadClaudeEnv();
    const verKey = `${statStamp(shared.LOCAL_CLAUDE_BIN)}|${statStamp(shared.SHARED_CLAUDE_BIN)}`;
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
        // Strictly parse stdout ONLY — never concatenate stderr warnings into JSON parsing.
        const parsed = parseAuthStatusStdout(authRes.stdout, authRes.ok);
        ({ loggedIn, authConfirmed, authMethod, accountEmail, accountName, subscriptionType } = parsed);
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

    // If CLI explicitly confirmed logged-out (`authConfirmed && !loggedIn`), NEVER fall back
    // to stale credential files to claim logged-in.
    if (loggedIn || !authConfirmed) {
      try {
        const cfg = JSON.parse(fs.readFileSync(CLAUDE_JSON_PATH, "utf8"));
        const acct = cfg && cfg.oauthAccount;
        if (acct && typeof acct === "object") {
          if (!accountEmail && acct.emailAddress) accountEmail = acct.emailAddress;
          if (!accountName && acct.displayName) accountName = acct.displayName;
          if (!subscriptionType && acct.billingType) subscriptionType = acct.billingType;
          if (!subscriptionType && acct.organizationName) subscriptionType = acct.organizationName;
          if (
            !authConfirmed &&
            !loggedIn &&
            acct.accountUuid &&
            fs.existsSync("/root/.claude/.credentials.json")
          ) {
            loggedIn = true;
            authMethod = authMethod || "claude.ai";
          }
        }
      } catch {
        // Ignore missing /root/.claude.json
      }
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
  OAUTH_URL_DIR,
  OPEN_URL_SCRIPT,
  initCpuSample,
  readGuestMetrics,
  sanitizePathEnv,
  resolveSafeLocale,
  parseAuthStatusStdout,
  loadRuntimeEnv,
  loadClaudeEnv,
  syncClaudePrivacy,
  writePrivateJson,
  ensureOpenUrlScript,
  execFileAsync,
  listWorkspaceProjects,
  statStamp,
  invalidateVersionCache,
  invalidateAuthCache,
  createSingleFlightStatusReader,
  createAgentStatusReader,
};
