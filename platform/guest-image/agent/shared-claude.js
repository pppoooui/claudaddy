"use strict";

const crypto = require("crypto");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { spawn, execSync } = require("child_process");

const SHARED_CLAUDE_DIR = "/opt/claudaddy-claude";
const SHARED_CLAUDE_LIB = "/opt/claudaddy-claude/lib/node_modules";
const SHARED_CLAUDE_PKG = "/opt/claudaddy-claude/lib/node_modules/@anthropic-ai/claude-code";
const SHARED_CLAUDE_BIN_DIR = "/opt/claudaddy-claude/bin";
const SHARED_CLAUDE_BIN = "/opt/claudaddy-claude/bin/claude";
const SHARED_CLAUDE_LOCK = "/opt/claudaddy-claude/.install.lock";
const LOCAL_CLAUDE_PKG = "/usr/local/lib/node_modules/@anthropic-ai/claude-code";

const STALE_LOCK_MS = 6 * 60 * 1000;
const STALE_ARTIFACT_MS = 10 * 60 * 1000;

let seedingClaude = false;
let sharedClaudeMounted = false;
let onWrapperUpdated = () => {};

function setOnWrapperUpdated(fn) {
  onWrapperUpdated = typeof fn === "function" ? fn : () => {};
}

function isSeedingClaude() {
  return seedingClaude;
}

function makeOwnerToken() {
  const rand =
    typeof crypto.randomUUID === "function"
      ? crypto.randomUUID()
      : crypto.randomBytes(12).toString("hex");
  const safeHost = String(os.hostname() || "vm").replace(/[^a-zA-Z0-9_-]/g, "_");
  return `${safeHost}-${process.pid}-${rand}`;
}

function ensureSharedClaudeMounted() {
  if (sharedClaudeMounted && fs.existsSync(SHARED_CLAUDE_DIR)) {
    return true;
  }
  try {
    fs.mkdirSync(SHARED_CLAUDE_DIR, { recursive: true });
    let alreadyMounted = false;
    try {
      execSync(`mountpoint -q ${SHARED_CLAUDE_DIR}`, { stdio: "ignore" });
      alreadyMounted = true;
    } catch {
      alreadyMounted = false;
    }
    if (!alreadyMounted) {
      execSync(`mount -t virtiofs claudaddy-claude ${SHARED_CLAUDE_DIR}`, {
        stdio: "ignore",
      });
    }
    sharedClaudeMounted = true;
    return true;
  } catch {
    return false;
  }
}

function readLockInfo(lockPath = SHARED_CLAUDE_LOCK) {
  try {
    const st = fs.statSync(lockPath);
    if (st.isDirectory()) {
      const [owner] = fs.readdirSync(lockPath);
      const heartbeatMs = owner ? fs.statSync(path.join(lockPath, owner)).mtimeMs : st.mtimeMs;
      return { owner, heartbeatMs, legacy: false };
    }
    let parsed = null;
    try {
      parsed = JSON.parse(fs.readFileSync(lockPath, "utf8"));
    } catch {
      parsed = null;
    }
    const heartbeatMs =
      parsed && typeof parsed.heartbeat_ms === "number"
        ? Math.max(parsed.heartbeat_ms, st.mtimeMs)
        : st.mtimeMs;
    return {
      owner: parsed && typeof parsed.owner === "string" ? parsed.owner : null,
      heartbeatMs,
      legacy: true,
    };
  } catch {
    return null;
  }
}

function isSharedInstallLocked(lockPath = SHARED_CLAUDE_LOCK, staleMs = STALE_LOCK_MS) {
  const info = readLockInfo(lockPath);
  if (!info) return false;
  if (Date.now() - info.heartbeatMs > staleMs) {
    // Re-check owner before removing stale lock to minimize race with a fresh acquirer
    try {
      const latest = readLockInfo(lockPath);
      if (latest && latest.owner === info.owner && Date.now() - latest.heartbeatMs > staleMs) {
        if (latest.legacy) fs.unlinkSync(lockPath);
        else if (latest.owner) releaseSharedLock(latest.owner, lockPath);
        else fs.rmdirSync(lockPath);
      }
    } catch {
      // Ignore
    }
    return Boolean(readLockInfo(lockPath));
  }
  return true;
}

function isLockOwnedBy(ownerToken, lockPath = SHARED_CLAUDE_LOCK) {
  if (!ownerToken) return false;
  const info = readLockInfo(lockPath);
  return Boolean(info && info.owner === ownerToken);
}

function renewSharedLock(ownerToken, lockPath = SHARED_CLAUDE_LOCK) {
  try {
    const now = new Date();
    fs.utimesSync(path.join(lockPath, ownerToken), now, now);
    return true;
  } catch {
    return false;
  }
}

function tryAcquireSharedLock(ownerToken, lockPath = SHARED_CLAUDE_LOCK, skipMount = false) {
  if (!skipMount && !ensureSharedClaudeMounted()) return false;
  if (isSharedInstallLocked(lockPath)) return false;
  const candidate = `${lockPath}.${ownerToken}`;
  try {
    fs.mkdirSync(candidate);
    fs.writeFileSync(path.join(candidate, ownerToken), "", { flag: "wx" });
    // rename can only replace an empty directory. A published lock always has its owner marker.
    fs.renameSync(candidate, lockPath);
    return true;
  } catch {
    return false;
  } finally {
    fs.rmSync(candidate, { recursive: true, force: true });
  }
}

function startLockHeartbeat(ownerToken, lockPath = SHARED_CLAUDE_LOCK, intervalMs = 15_000) {
  const timer = setInterval(() => {
    renewSharedLock(ownerToken, lockPath);
  }, intervalMs);
  if (typeof timer.unref === "function") timer.unref();
  return () => clearInterval(timer);
}

function releaseSharedLock(ownerToken, lockPath = SHARED_CLAUDE_LOCK) {
  try {
    fs.unlinkSync(path.join(lockPath, ownerToken));
    try {
      fs.rmdirSync(lockPath);
    } catch (err) {
      if (!["ENOENT", "ENOTEMPTY", "EEXIST"].includes(err.code)) throw err;
    }
    return true;
  } catch {
    return false;
  }
}

function resolveClaudeEntryRelative(pkgDir) {
  try {
    const pkg = JSON.parse(fs.readFileSync(path.join(pkgDir, "package.json"), "utf8"));
    if (typeof pkg.bin === "string" && pkg.bin.trim()) {
      return pkg.bin.trim().replace(/^\.\//, "");
    }
    if (pkg.bin && typeof pkg.bin === "object") {
      if (typeof pkg.bin.claude === "string" && pkg.bin.claude.trim()) {
        return pkg.bin.claude.trim().replace(/^\.\//, "");
      }
      const first = Object.values(pkg.bin).find((v) => typeof v === "string" && v.trim());
      if (first) return first.trim().replace(/^\.\//, "");
    }
  } catch {
    // Fall back to default cli.js
  }
  return "cli.js";
}

function isDirectExecutable(filePath) {
  try {
    const fd = fs.openSync(filePath, "r");
    const buf = Buffer.alloc(4);
    const n = fs.readSync(fd, buf, 0, 4, 0);
    fs.closeSync(fd);
    if (n >= 4 && buf[0] === 0x7f && buf[1] === 0x45 && buf[2] === 0x4c && buf[3] === 0x46) {
      return true;
    }
    if (n >= 2 && buf[0] === 0x23 && buf[1] === 0x21) {
      return true;
    }
  } catch {
    // Fall back to extension check
  }
  return !/\.(?:c?m?js)$/i.test(filePath);
}

function writeSharedClaudeWrapper(pkgDir, ownerToken = null) {
  const relEntry = resolveClaudeEntryRelative(pkgDir);
  const absEntry = path.posix.join(SHARED_CLAUDE_PKG, relEntry);
  fs.mkdirSync(SHARED_CLAUDE_BIN_DIR, { recursive: true });
  try {
    fs.chmodSync(absEntry, 0o755);
  } catch {
    // Non-fatal
  }
  const direct = isDirectExecutable(absEntry);
  const script = direct
    ? `#!/usr/bin/env sh\nexec "${absEntry}" "$@"\n`
    : `#!/usr/bin/env sh\nexec node "${absEntry}" "$@"\n`;
  const suffix = ownerToken || makeOwnerToken();
  const tmpBin = `${SHARED_CLAUDE_BIN}.tmp.${suffix}`;
  fs.writeFileSync(tmpBin, script, { mode: 0o755 });
  fs.renameSync(tmpBin, SHARED_CLAUDE_BIN);
  onWrapperUpdated();
}

function syncGuestClaudeLinks() {
  try {
    fs.mkdirSync("/etc/profile.d", { recursive: true });
    fs.writeFileSync(
      "/etc/profile.d/claudaddy-shared-claude.sh",
      'export PATH="/opt/claudaddy-claude/bin:$PATH"\n',
      { mode: 0o644 },
    );
  } catch {
    // Non-fatal
  }

  try {
    if (fs.existsSync(path.join(SHARED_CLAUDE_PKG, "package.json"))) {
      let needsHeal = !fs.existsSync(SHARED_CLAUDE_BIN);
      if (!needsHeal) {
        const cur = fs.readFileSync(SHARED_CLAUDE_BIN, "utf8");
        if (cur.includes("exec node ") && cur.includes(".exe")) {
          needsHeal = true;
        }
      }
      if (needsHeal) {
        writeSharedClaudeWrapper(SHARED_CLAUDE_PKG);
      }
    }
  } catch {
    // Non-fatal
  }

  if (!fs.existsSync(SHARED_CLAUDE_BIN)) return;

  try {
    let needsLink = true;
    try {
      const target = fs.readlinkSync("/usr/local/bin/claude");
      if (target === SHARED_CLAUDE_BIN) needsLink = false;
    } catch {
      needsLink = true;
    }
    if (needsLink) {
      try {
        fs.unlinkSync("/usr/local/bin/claude");
      } catch {
        // Ignore
      }
      fs.symlinkSync(SHARED_CLAUDE_BIN, "/usr/local/bin/claude");
    }
  } catch {
    // Non-fatal
  }

  try {
    if (fs.existsSync(LOCAL_CLAUDE_PKG)) {
      fs.rmSync(LOCAL_CLAUDE_PKG, { recursive: true, force: true });
    }
  } catch {
    // Non-fatal
  }

  try {
    const helperBody = `#!/usr/bin/env bash
export PATH="/opt/claudaddy-claude/bin:/usr/local/bin:/usr/bin:/bin:$PATH"
if command -v claude >/dev/null 2>&1; then
  exec claude "$@"
fi
printf '\\n\\033[1;33m[Claudaddy]\\033[0m 请先在图形界面点击「一键安装」完成一次共享官方 Claude Code 安装。\\n\\n'
exit 1
`;
    fs.writeFileSync("/usr/local/bin/claudaddy-claude", helperBody, { mode: 0o755 });
  } catch {
    // Non-fatal
  }
}

function cleanupOldSharedArtifacts(currentOwnerToken = null) {
  try {
    const sharedLibRoot = path.join(SHARED_CLAUDE_DIR, "lib");
    const now = Date.now();
    if (fs.existsSync(sharedLibRoot)) {
      for (const name of fs.readdirSync(sharedLibRoot)) {
        if (!name.startsWith(".node_modules.old.") && !name.startsWith(".node_modules.tmp.")) {
          continue;
        }
        if (currentOwnerToken && name.endsWith(`.${currentOwnerToken}`)) {
          continue;
        }
        const full = path.join(sharedLibRoot, name);
        try {
          const st = fs.statSync(full);
          if (now - st.mtimeMs >= STALE_ARTIFACT_MS) {
            fs.rmSync(full, { recursive: true, force: true });
          }
        } catch {
          // Ignore
        }
      }
    }
  } catch {
    // Non-fatal
  }
  try {
    fs.rmSync("/root/.npm/_cacache", { recursive: true, force: true });
  } catch {
    // Non-fatal
  }
}

function seedSharedClaudeFromLocalAsync() {
  if (seedingClaude) return;
  if (!ensureSharedClaudeMounted()) return;
  if (fs.existsSync(SHARED_CLAUDE_BIN)) {
    syncGuestClaudeLinks();
    return;
  }
  if (!fs.existsSync(path.join(LOCAL_CLAUDE_PKG, "package.json"))) return;
  const ownerToken = makeOwnerToken();
  if (!tryAcquireSharedLock(ownerToken)) return;

  seedingClaude = true;
  const stopHeartbeat = startLockHeartbeat(ownerToken);
  const scopeDir = path.join(SHARED_CLAUDE_LIB, "@anthropic-ai");
  const tmpDest = path.join(scopeDir, `.claude-code-seed-${ownerToken}`);
  try {
    fs.mkdirSync(scopeDir, { recursive: true });
    fs.rmSync(tmpDest, { recursive: true, force: true });
  } catch {
    // Ignore
  }

  const cpChild = spawn("cp", ["-a", LOCAL_CLAUDE_PKG, tmpDest], { stdio: "ignore" });
  const finish = () => {
    stopHeartbeat();
    releaseSharedLock(ownerToken);
    seedingClaude = false;
  };
  cpChild.on("close", (code) => {
    try {
      if (code === 0 && isLockOwnedBy(ownerToken) && !fs.existsSync(SHARED_CLAUDE_BIN)) {
        if (fs.existsSync(SHARED_CLAUDE_PKG)) {
          fs.rmSync(SHARED_CLAUDE_PKG, { recursive: true, force: true });
        }
        fs.renameSync(tmpDest, SHARED_CLAUDE_PKG);
        writeSharedClaudeWrapper(SHARED_CLAUDE_PKG, ownerToken);
        syncGuestClaudeLinks();
      } else {
        fs.rmSync(tmpDest, { recursive: true, force: true });
      }
    } catch {
      // Non-fatal
    } finally {
      finish();
    }
  });
  cpChild.on("error", () => {
    try {
      fs.rmSync(tmpDest, { recursive: true, force: true });
    } catch {
      // Ignore
    }
    finish();
  });
}

async function publishStagedToShared(stageDir, ownerToken) {
  if (!isLockOwnedBy(ownerToken)) {
    throw new Error("共享安装锁已失效或被其他虚拟机接管，已取消发布以防止破坏共享目录");
  }
  const stagedModules = path.join(stageDir, "lib", "node_modules");
  const stagedPkg = path.join(stagedModules, "@anthropic-ai", "claude-code");
  if (!fs.existsSync(path.join(stagedPkg, "package.json"))) {
    throw new Error("未在安装产物中找到 @anthropic-ai/claude-code");
  }
  const sharedLibRoot = path.join(SHARED_CLAUDE_DIR, "lib");
  fs.mkdirSync(sharedLibRoot, { recursive: true });
  const tmpLib = path.join(sharedLibRoot, `.node_modules.tmp.${ownerToken}`);
  const oldLib = path.join(sharedLibRoot, `.node_modules.old.${ownerToken}`);
  fs.rmSync(tmpLib, { recursive: true, force: true });
  fs.rmSync(oldLib, { recursive: true, force: true });
  await fs.promises.cp(stagedModules, tmpLib, { recursive: true, verbatimSymlinks: true });
  if (!isLockOwnedBy(ownerToken)) {
    fs.rmSync(tmpLib, { recursive: true, force: true });
    throw new Error("发布前共享安装锁已失效，已安全中止");
  }
  if (fs.existsSync(SHARED_CLAUDE_LIB)) {
    fs.renameSync(SHARED_CLAUDE_LIB, oldLib);
  }
  fs.renameSync(tmpLib, SHARED_CLAUDE_LIB);
  fs.rmSync(oldLib, { recursive: true, force: true });
  writeSharedClaudeWrapper(SHARED_CLAUDE_PKG, ownerToken);
  syncGuestClaudeLinks();
  cleanupOldSharedArtifacts(ownerToken);
}

module.exports = {
  SHARED_CLAUDE_DIR,
  SHARED_CLAUDE_LIB,
  SHARED_CLAUDE_PKG,
  SHARED_CLAUDE_BIN_DIR,
  SHARED_CLAUDE_BIN,
  SHARED_CLAUDE_LOCK,
  LOCAL_CLAUDE_PKG,
  setOnWrapperUpdated,
  isSeedingClaude,
  makeOwnerToken,
  ensureSharedClaudeMounted,
  readLockInfo,
  isSharedInstallLocked,
  isLockOwnedBy,
  renewSharedLock,
  tryAcquireSharedLock,
  startLockHeartbeat,
  releaseSharedLock,
  syncGuestClaudeLinks,
  seedSharedClaudeFromLocalAsync,
  publishStagedToShared,
};
