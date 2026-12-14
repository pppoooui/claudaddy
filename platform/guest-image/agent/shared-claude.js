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
const LOCAL_CLAUDE_BIN = "/usr/local/bin/claude";
const LOCAL_CLAUDE_STORE = "/usr/local/lib/claudaddy-claude";
const LOCAL_CLAUDE_CURRENT = "/usr/local/lib/claudaddy-claude/current";

const STALE_LOCK_MS = 6 * 60 * 1000;
const STALE_ARTIFACT_MS = 10 * 60 * 1000;

// Strict POSIX relative path allowlist: no absolute paths, no shell metacharacters, no whitespace.
const SAFE_REL_ENTRY_RE = /^[A-Za-z0-9._/-]+$/;

let seedingClaude = false;
let sharedClaudeMounted = false;
let onWrapperUpdated = () => {};

function setOnWrapperUpdated(fn) {
  onWrapperUpdated = typeof fn === "function" ? fn : () => {};
}

function isSeedingClaude() {
  return seedingClaude;
}

function shSingleQuote(value) {
  return `'${String(value).replace(/'/g, `'\\''`)}'`;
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

function isSharedClaudeWritable(dir = SHARED_CLAUDE_DIR) {
  if (dir === SHARED_CLAUDE_DIR && !ensureSharedClaudeMounted()) {
    return false;
  }
  try {
    fs.accessSync(dir, fs.constants.W_OK);
  } catch {
    return false;
  }
  const probe = path.join(
    dir,
    `.claudaddy-write-probe-${process.pid}-${crypto.randomBytes(4).toString("hex")}`,
  );
  let fd = null;
  try {
    fd = fs.openSync(probe, "wx", 0o600);
    return true;
  } catch {
    return false;
  } finally {
    if (fd !== null) {
      try {
        fs.closeSync(fd);
      } catch {
        // Ignore
      }
    }
    try {
      fs.unlinkSync(probe);
    } catch {
      // Ignore
    }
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
      // Ignore (e.g. EROFS on read-only mount)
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
  if (!skipMount && !isSharedClaudeWritable()) return false;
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
    try {
      fs.rmSync(candidate, { recursive: true, force: true });
    } catch {
      // Ignore (e.g. EROFS)
    }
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

function validateClaudeEntryRelative(pkgDir, rawRel) {
  if (typeof rawRel !== "string") return null;
  let rel = rawRel.trim();
  if (!rel) return null;
  while (rel.startsWith("./")) {
    rel = rel.slice(2);
  }
  if (!rel || rel.startsWith("/") || rel.includes("\\") || rel.includes("\0")) {
    return null;
  }
  if (!SAFE_REL_ENTRY_RE.test(rel)) {
    return null;
  }
  const parts = rel.split("/");
  if (parts.some((seg) => !seg || seg === "." || seg === "..")) {
    return null;
  }
  const base = path.posix.resolve(pkgDir);
  const resolved = path.posix.resolve(base, rel);
  if (!resolved.startsWith(`${base}/`)) {
    return null;
  }
  return rel;
}

function resolveClaudeEntryRelative(pkgDir) {
  try {
    const pkg = JSON.parse(fs.readFileSync(path.join(pkgDir, "package.json"), "utf8"));
    const candidates = [];
    if (typeof pkg.bin === "string" && pkg.bin.trim()) {
      candidates.push(pkg.bin);
    } else if (pkg.bin && typeof pkg.bin === "object" && !Array.isArray(pkg.bin)) {
      if (typeof pkg.bin.claude === "string" && pkg.bin.claude.trim()) {
        candidates.push(pkg.bin.claude);
      }
      for (const val of Object.values(pkg.bin)) {
        if (typeof val === "string" && val.trim()) {
          candidates.push(val);
        }
      }
    }
    for (const candidate of candidates) {
      const validated = validateClaudeEntryRelative(pkgDir, candidate);
      if (validated) return validated;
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

function writeClaudeWrapper({ pkgDir, targetPkgDir, binPath, ownerToken = null }) {
  const effectiveTargetDir = targetPkgDir || pkgDir;
  const relEntry = resolveClaudeEntryRelative(pkgDir);
  const validated = validateClaudeEntryRelative(effectiveTargetDir, relEntry);
  if (!validated) {
    throw new Error(`Refusing unsafe Claude CLI entrypoint: ${relEntry}`);
  }
  const absEntry = path.posix.resolve(effectiveTargetDir, validated);
  const probeEntry = path.posix.resolve(pkgDir, validated);
  fs.mkdirSync(path.posix.dirname(binPath), { recursive: true });
  try {
    fs.chmodSync(probeEntry, 0o755);
  } catch {
    // Non-fatal (e.g. read-only mount)
  }
  const direct = isDirectExecutable(probeEntry);
  const quotedEntry = shSingleQuote(absEntry);
  const script = direct
    ? `#!/usr/bin/env sh\nexec ${quotedEntry} "$@"\n`
    : `#!/usr/bin/env sh\nexec node ${quotedEntry} "$@"\n`;
  const suffix = ownerToken || makeOwnerToken();
  const tmpBin = `${binPath}.tmp.${suffix}`;
  fs.writeFileSync(tmpBin, script, { mode: 0o755 });
  fs.renameSync(tmpBin, binPath);
  onWrapperUpdated();
  return script;
}

function writeSharedClaudeWrapper(pkgDir, ownerToken = null) {
  return writeClaudeWrapper({
    pkgDir,
    targetPkgDir: SHARED_CLAUDE_PKG,
    binPath: SHARED_CLAUDE_BIN,
    ownerToken,
  });
}

function isSymlinkTo(linkPath, expectedTarget) {
  try {
    return fs.readlinkSync(linkPath) === expectedTarget;
  } catch {
    return false;
  }
}

function syncGuestClaudeLinks() {
  // Never prepend /opt/claudaddy-claude/bin ahead of /usr/local/bin:/usr/bin:/bin.
  // Remove any legacy profile.d snippet from older images.
  try {
    fs.rmSync("/etc/profile.d/claudaddy-shared-claude.sh", { force: true });
  } catch {
    // Non-fatal
  }

  // Only attempt to heal the shared wrapper if /opt/claudaddy-claude is actually writable (legacy).
  try {
    if (fs.existsSync(path.join(SHARED_CLAUDE_PKG, "package.json")) && isSharedClaudeWritable()) {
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
    // Non-fatal (e.g. EROFS on read-only mount)
  }

  // Prefer the VM's isolated local install at /usr/local/bin/claude.
  // Never delete LOCAL_CLAUDE_PKG.
  const hasLocalPkg = fs.existsSync(path.join(LOCAL_CLAUDE_PKG, "package.json"));
  const localBinPointsToShared = isSymlinkTo(LOCAL_CLAUDE_BIN, SHARED_CLAUDE_BIN);
  const localBinValid = fs.existsSync(LOCAL_CLAUDE_BIN);

  if (hasLocalPkg && (!localBinValid || localBinPointsToShared)) {
    try {
      writeClaudeWrapper({
        pkgDir: LOCAL_CLAUDE_PKG,
        targetPkgDir: LOCAL_CLAUDE_PKG,
        binPath: LOCAL_CLAUDE_BIN,
      });
    } catch {
      // Non-fatal
    }
  } else if (!localBinValid && !hasLocalPkg && fs.existsSync(SHARED_CLAUDE_BIN)) {
    // Only link /usr/local/bin/claude -> /opt/claudaddy-claude/bin/claude when no local install exists.
    try {
      fs.mkdirSync(path.posix.dirname(LOCAL_CLAUDE_BIN), { recursive: true });
      try {
        fs.unlinkSync(LOCAL_CLAUDE_BIN);
      } catch {
        // Ignore
      }
      fs.symlinkSync(SHARED_CLAUDE_BIN, LOCAL_CLAUDE_BIN);
    } catch {
      // Non-fatal
    }
  }

  try {
    const helperBody = `#!/usr/bin/env bash
export PATH="/usr/local/bin:/usr/bin:/bin:$PATH"
if command -v claude >/dev/null 2>&1; then
  exec claude "$@"
fi
printf '\\n\\033[1;33m[Claudaddy]\\033[0m 请先在图形界面点击「一键安装」完成官方 Claude Code 安装。\\n\\n'
exit 1
`;
    fs.writeFileSync("/usr/local/bin/claudaddy-claude", helperBody, { mode: 0o755 });
  } catch {
    // Non-fatal
  }
}

function cleanupOldReleases(releasesDir, activeReleaseName, currentOwnerToken = null) {
  try {
    if (!fs.existsSync(releasesDir)) return;
    const now = Date.now();
    for (const name of fs.readdirSync(releasesDir)) {
      if (activeReleaseName && name === activeReleaseName) continue;
      if (currentOwnerToken && name.endsWith(currentOwnerToken)) continue;
      const full = path.join(releasesDir, name);
      try {
        const st = fs.statSync(full);
        if (now - st.mtimeMs >= STALE_ARTIFACT_MS) {
          fs.rmSync(full, { recursive: true, force: true });
        }
      } catch {
        // Ignore
      }
    }
  } catch {
    // Non-fatal
  }
}

function cleanupOldSharedArtifacts(currentOwnerToken = null) {
  try {
    const sharedLibRoot = path.join(SHARED_CLAUDE_DIR, "lib");
    const now = Date.now();
    let activeReleaseName = null;
    try {
      const target = fs.readlinkSync(SHARED_CLAUDE_LIB);
      if (target.startsWith("releases/")) {
        activeReleaseName = path.posix.basename(target);
      }
    } catch {
      // Ignore
    }
    cleanupOldReleases(path.join(sharedLibRoot, "releases"), activeReleaseName, currentOwnerToken);
    if (fs.existsSync(sharedLibRoot)) {
      for (const name of fs.readdirSync(sharedLibRoot)) {
        if (
          !name.startsWith(".node_modules.old.") &&
          !name.startsWith(".node_modules.tmp.") &&
          !name.startsWith(".node_modules.link.")
        ) {
          continue;
        }
        if (currentOwnerToken && name.endsWith(`.${currentOwnerToken}`)) {
          continue;
        }
        const full = path.join(sharedLibRoot, name);
        try {
          const st = fs.lstatSync(full);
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
  if (!isSharedClaudeWritable()) return;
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

function atomicSymlinkSwap(linkPath, target, suffix) {
  const parent = path.dirname(linkPath);
  const base = path.basename(linkPath);
  fs.mkdirSync(parent, { recursive: true });

  let existingStat = null;
  try {
    existingStat = fs.lstatSync(linkPath);
  } catch (err) {
    if (!err || err.code !== "ENOENT") throw err;
  }

  // If an older non-symlink directory exists at linkPath, migrate it aside once.
  let legacyDir = null;
  if (existingStat && existingStat.isDirectory() && !existingStat.isSymbolicLink()) {
    legacyDir = path.join(parent, `.${base}.old.${suffix}`);
    fs.rmSync(legacyDir, { recursive: true, force: true });
    fs.renameSync(linkPath, legacyDir);
  }

  const tmpLink = path.join(parent, `.${base}.link.${suffix}`);
  fs.rmSync(tmpLink, { force: true });
  fs.symlinkSync(target, tmpLink);
  fs.renameSync(tmpLink, linkPath);

  if (legacyDir) {
    try {
      fs.rmSync(legacyDir, { recursive: true, force: true });
    } catch {
      // Non-fatal
    }
  }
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
  const releasesDir = path.join(sharedLibRoot, "releases");
  const releaseName = `rel-${ownerToken}`;
  const releasePath = path.join(releasesDir, releaseName);
  fs.mkdirSync(releasesDir, { recursive: true });
  fs.rmSync(releasePath, { recursive: true, force: true });
  await fs.promises.cp(stagedModules, releasePath, { recursive: true, verbatimSymlinks: true });
  if (!isLockOwnedBy(ownerToken)) {
    fs.rmSync(releasePath, { recursive: true, force: true });
    throw new Error("发布前共享安装锁已失效，已安全中止");
  }
  // Single atomic symlink swap (zero window where SHARED_CLAUDE_LIB is missing)
  atomicSymlinkSwap(SHARED_CLAUDE_LIB, path.posix.join("releases", releaseName), ownerToken);
  writeSharedClaudeWrapper(SHARED_CLAUDE_PKG, ownerToken);
  syncGuestClaudeLinks();
  cleanupOldSharedArtifacts(ownerToken);
}

async function publishStagedToLocal(stageDir, ownerToken) {
  const stagedModules = path.join(stageDir, "lib", "node_modules");
  const stagedPkg = path.join(stagedModules, "@anthropic-ai", "claude-code");
  if (!fs.existsSync(path.join(stagedPkg, "package.json"))) {
    throw new Error("未在安装产物中找到 @anthropic-ai/claude-code");
  }
  const releasesDir = path.join(LOCAL_CLAUDE_STORE, "releases");
  const releaseName = `rel-${ownerToken}`;
  const releaseDir = path.join(releasesDir, releaseName);
  const releaseModules = path.join(releaseDir, "node_modules");
  fs.mkdirSync(releasesDir, { recursive: true });
  fs.rmSync(releaseDir, { recursive: true, force: true });
  await fs.promises.cp(stagedModules, releaseModules, { recursive: true, verbatimSymlinks: true });

  // Atomically flip /usr/local/lib/claudaddy-claude/current -> releases/rel-<token>
  atomicSymlinkSwap(LOCAL_CLAUDE_CURRENT, path.posix.join("releases", releaseName), ownerToken);

  // Link /usr/local/lib/node_modules/@anthropic-ai/claude-code -> current package
  const currentPkg = path.posix.join(
    LOCAL_CLAUDE_CURRENT,
    "node_modules",
    "@anthropic-ai",
    "claude-code",
  );
  atomicSymlinkSwap(LOCAL_CLAUDE_PKG, currentPkg, ownerToken);

  // Atomically replace /usr/local/bin/claude wrapper pointing to the local VM install
  writeClaudeWrapper({
    pkgDir: path.join(releaseModules, "@anthropic-ai", "claude-code"),
    targetPkgDir: LOCAL_CLAUDE_PKG,
    binPath: LOCAL_CLAUDE_BIN,
    ownerToken,
  });
  syncGuestClaudeLinks();
  cleanupOldReleases(releasesDir, releaseName, ownerToken);
  try {
    fs.rmSync("/root/.npm/_cacache", { recursive: true, force: true });
  } catch {
    // Non-fatal
  }
}

module.exports = {
  SHARED_CLAUDE_DIR,
  SHARED_CLAUDE_LIB,
  SHARED_CLAUDE_PKG,
  SHARED_CLAUDE_BIN_DIR,
  SHARED_CLAUDE_BIN,
  SHARED_CLAUDE_LOCK,
  LOCAL_CLAUDE_PKG,
  LOCAL_CLAUDE_BIN,
  LOCAL_CLAUDE_STORE,
  LOCAL_CLAUDE_CURRENT,
  setOnWrapperUpdated,
  isSeedingClaude,
  shSingleQuote,
  makeOwnerToken,
  ensureSharedClaudeMounted,
  isSharedClaudeWritable,
  readLockInfo,
  isSharedInstallLocked,
  isLockOwnedBy,
  renewSharedLock,
  tryAcquireSharedLock,
  startLockHeartbeat,
  releaseSharedLock,
  validateClaudeEntryRelative,
  resolveClaudeEntryRelative,
  writeClaudeWrapper,
  writeSharedClaudeWrapper,
  syncGuestClaudeLinks,
  seedSharedClaudeFromLocalAsync,
  publishStagedToShared,
  publishStagedToLocal,
};
