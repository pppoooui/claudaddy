const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");

const daemon = require("./claudaddy-agent-daemon");
const shared = require("./agent/shared-claude");
const statusMod = require("./agent/status");
const sessionsMod = require("./agent/sessions");
const authInstall = require("./agent/auth-install");

test("explicit cwd must identify the requested guest directory", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "guest-cwd-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const realRoot = fs.realpathSync(root);
  const file = path.join(root, "file");
  fs.writeFileSync(file, "");
  for (const cwd of [path.join(root, "missing"), file, ""]) {
    assert.equal(daemon.resolveChatCwd(cwd).ok, false);
  }
  assert.deepEqual(daemon.resolveChatCwd(root), { ok: true, cwd: realRoot });
  const fallback = daemon.resolveChatCwd(undefined);
  if (fallback.ok) assert.match(fallback.cwd, /^\/workspace(?:\/|$)/);
  else assert.match(fallback.error, /挂载|目录/);
});

test("P1-6: resolveSafeCwd rejects '..' traversal, revoked siblings, and symlink escapes while allowing valid subdirs", (t) => {
  const workspace = fs.mkdtempSync(path.join(os.tmpdir(), "guest-ws-"));
  const outside = fs.mkdtempSync(path.join(os.tmpdir(), "guest-outside-"));
  t.after(() => {
    fs.rmSync(workspace, { recursive: true, force: true });
    fs.rmSync(outside, { recursive: true, force: true });
  });

  const validMount = path.join(workspace, "valid");
  const validSubdir = path.join(validMount, "nested", "sub");
  const revokedMount = path.join(workspace, "revoked");
  fs.mkdirSync(validSubdir, { recursive: true });
  fs.mkdirSync(revokedMount, { recursive: true });

  // Symlink inside validMount pointing outside allowed root
  const symlinkEscape = path.join(validMount, "escape-link");
  fs.symlinkSync(outside, symlinkEscape);

  // Symlink inside validMount pointing to revoked sibling
  const symlinkToRevoked = path.join(validMount, "revoked-link");
  fs.symlinkSync(revokedMount, symlinkToRevoked);

  const opts = { allowedRoots: [validMount] };

  // Valid mount and nested subdir succeed
  assert.deepEqual(daemon.resolveSafeCwd(validMount, opts), {
    ok: true,
    cwd: fs.realpathSync(validMount),
  });
  assert.deepEqual(daemon.resolveSafeCwd(validSubdir, opts), {
    ok: true,
    cwd: fs.realpathSync(validSubdir),
  });

  // Literal '..' traversal to revoked sibling is rejected
  const traversalPath = `${validMount}/../revoked`;
  assert.equal(daemon.resolveSafeCwd(traversalPath, opts).ok, false);
  assert.equal(daemon.resolveSafeCwd("/workspace/valid/../revoked", opts).ok, false);

  // Direct access to unmounted/revoked sibling is rejected
  assert.equal(daemon.resolveSafeCwd(revokedMount, opts).ok, false);

  // Symlink escapes outside allowed root or into revoked sibling are rejected
  assert.equal(daemon.resolveSafeCwd(symlinkEscape, opts).ok, false);
  assert.equal(daemon.resolveSafeCwd(symlinkToRevoked, opts).ok, false);
});

test("P0-2: validateClaudeEntryRelative and writeClaudeWrapper block traversal and shell injection", (t) => {
  const pkgDir = fs.mkdtempSync(path.join(os.tmpdir(), "claude-pkg-"));
  const binDir = fs.mkdtempSync(path.join(os.tmpdir(), "claude-bin-"));
  t.after(() => {
    fs.rmSync(pkgDir, { recursive: true, force: true });
    fs.rmSync(binDir, { recursive: true, force: true });
  });

  assert.equal(shared.validateClaudeEntryRelative(pkgDir, "./bin/claude.js"), "bin/claude.js");
  assert.equal(shared.validateClaudeEntryRelative(pkgDir, "cli.js"), "cli.js");

  for (const bad of [
    "../escape.js",
    "bin/../../etc/passwd",
    "/usr/bin/id",
    'bin/cli$(id).js',
    'bin/cli`id`.js',
    'bin/cli";id;#.js',
    "bin/cli.js;rm -rf /",
    "bin/cli with spaces.js",
    "",
  ]) {
    assert.equal(shared.validateClaudeEntryRelative(pkgDir, bad), null, `expected reject: ${bad}`);
  }

  // Malicious package.json bin falls back safely to cli.js
  fs.writeFileSync(
    path.join(pkgDir, "package.json"),
    JSON.stringify({ name: "@anthropic-ai/claude-code", bin: { claude: "../$(id)/evil.js" } }),
  );
  fs.writeFileSync(path.join(pkgDir, "cli.js"), "console.log('ok');\n");
  assert.equal(shared.resolveClaudeEntryRelative(pkgDir), "cli.js");

  const binPath = path.join(binDir, "claude");
  const script = shared.writeClaudeWrapper({ pkgDir, targetPkgDir: pkgDir, binPath });
  // Wrapper must use single quotes around path (no double-quoted expansion of absEntry)
  assert.match(script, /^#!\/usr\/bin\/env sh\nexec node '[^']+' "\$@"\n$/);
});

test("P0-2 & P1-1: loadRuntimeEnv never prepends shared dir to PATH and strips CLAUDADDY_AGENT_TOKEN", (t) => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "env-sh-"));
  t.after(() => fs.rmSync(tmpDir, { recursive: true, force: true }));

  const envFile = path.join(tmpDir, "env.sh");
  fs.writeFileSync(
    envFile,
    [
      "export PATH='/opt/claudaddy-claude/bin:/usr/local/bin:/usr/bin:/bin'",
      "export CLAUDADDY_AGENT_TOKEN='super-secret-token-should-never-leak-123456'",
      "export TZ='America/New_York'",
      "export LANG='invalid locale;id'",
    ].join("\n"),
  );

  process.env.CLAUDADDY_AGENT_TOKEN = "leaked-env-token-0123456789abcdef";
  const env = statusMod.loadRuntimeEnv(envFile);
  delete process.env.CLAUDADDY_AGENT_TOKEN;

  assert.equal(env.CLAUDADDY_AGENT_TOKEN, undefined);
  assert.equal(env.PATH.includes("/opt/claudaddy-claude/bin"), false);
  assert.equal(env.PATH.startsWith("/usr/local/bin:/usr/bin:/bin"), true);
  assert.equal(env.TZ, "America/New_York");
  assert.match(env.LANG, /^(?:en_US\.UTF-8|C\.UTF-8)$/);
});

test("P1-1 & P1-3: fail-closed auth, timing-safe compare, Origin rejection, and JSON Content-Type", (t) => {
  const validToken = "a".repeat(48);

  // Fail closed when token is empty or < 32 chars
  assert.equal(daemon.isAuthTokenConfigured(""), false);
  assert.equal(daemon.isAuthTokenConfigured("short-token"), false);
  assert.equal(daemon.isAuthTokenConfigured(validToken), true);

  assert.equal(
    daemon.checkHttpRequestSecurity({ method: "GET", headers: {} }, "").status,
    401,
  );
  assert.equal(
    daemon.checkHttpRequestSecurity({ method: "GET", headers: { authorization: "Bearer short" } }, "short").status,
    401,
  );

  // Origin header rejected with 403 even with valid token
  assert.equal(
    daemon.checkHttpRequestSecurity(
      {
        method: "GET",
        headers: {
          authorization: `Bearer ${validToken}`,
          origin: "https://evil.example",
        },
      },
      validToken,
    ).status,
    403,
  );

  // POST without application/json rejected with 415
  assert.equal(
    daemon.checkHttpRequestSecurity(
      {
        method: "POST",
        headers: {
          authorization: `Bearer ${validToken}`,
          "content-type": "text/plain",
        },
      },
      validToken,
    ).status,
    415,
  );

  // Valid GET and valid application/json POST succeed
  assert.equal(
    daemon.checkHttpRequestSecurity(
      {
        method: "GET",
        headers: { authorization: `Bearer ${validToken}` },
      },
      validToken,
    ).ok,
    true,
  );
  assert.equal(
    daemon.checkHttpRequestSecurity(
      {
        method: "POST",
        headers: {
          authorization: `Bearer ${validToken}`,
          "content-type": "application/json; charset=utf-8",
        },
      },
      validToken,
    ).ok,
    true,
  );

  // loadAuthToken reads token file and scrubs process.env.CLAUDADDY_AGENT_TOKEN
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "token-file-"));
  t.after(() => fs.rmSync(tmpDir, { recursive: true, force: true }));
  const tokenFile = path.join(tmpDir, "agent.token");
  fs.writeFileSync(tokenFile, `${validToken}\n`, { mode: 0o600 });
  process.env.CLAUDADDY_AGENT_TOKEN = "legacy-env-token";
  const loaded = daemon.loadAuthToken(tokenFile);
  assert.equal(loaded, validToken);
  assert.equal(process.env.CLAUDADDY_AGENT_TOKEN, undefined);
});

test("P1-24 & P2-14: OAuth URL allowlist rejects untrusted domains and install-claude rejects concurrent 409", async () => {
  assert.equal(
    authInstall.extractOauthUrl("https://claude.ai/oauth/authorize?code=123"),
    "https://claude.ai/oauth/authorize?code=123",
  );
  assert.equal(
    authInstall.extractOauthUrl("https://console.anthropic.com/oauth/authorize?x=1"),
    "https://console.anthropic.com/oauth/authorize?x=1",
  );
  assert.equal(
    authInstall.extractOauthUrl("https://evil.example/oauth/authorize?code=123"),
    null,
  );

  // Concurrency guard returns 409 when state.installingClaude is already true
  let sentStatus = null;
  let sentPayload = null;
  const handlers = authInstall.createAuthInstallHandlers({
    readJsonBody: async () => ({}),
    sendJson: (_res, status, data) => {
      sentStatus = status;
      sentPayload = data;
    },
    getAgentStatus: async () => ({}),
    state: { installingClaude: true, activeLoginChild: null },
  });
  await handlers.handleInstallClaude({}, {});
  assert.equal(sentStatus, 409);
  assert.ok(sentPayload && typeof sentPayload.error === "string");
});

test("First-Pass P2-3: listNativeSessions caches unchanged files and reparses on modification", async (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "sessions-cache-"));
  t.after(() => {
    sessionsMod.clearSessionSummaryCache();
    fs.rmSync(root, { recursive: true, force: true });
  });
  sessionsMod.clearSessionSummaryCache();

  const projDir = path.join(root, "-workspace-demo");
  fs.mkdirSync(projDir, { recursive: true });
  const sessionFile = path.join(projDir, "sess_0001.jsonl");
  const line1 = JSON.stringify({
    type: "user",
    cwd: "/workspace/demo",
    message: { content: "Hello world session" },
  });
  fs.writeFileSync(sessionFile, `${line1}\n`);

  const first = await sessionsMod.listNativeSessions(root);
  assert.equal(first.length, 1);
  assert.equal(first[0].message_count, 1);
  assert.equal(sessionsMod.getSessionCacheStats().parses, 1);

  // Second poll without changes must reuse cache (0 additional parses)
  const second = await sessionsMod.listNativeSessions(root);
  assert.equal(second.length, 1);
  assert.equal(sessionsMod.getSessionCacheStats().parses, 1);

  // Appending a message changes size/mtime -> triggers exactly 1 re-parse
  const line2 = JSON.stringify({
    type: "assistant",
    message: { content: [{ type: "text", text: "Reply" }] },
  });
  fs.appendFileSync(sessionFile, `${line2}\n`);
  const third = await sessionsMod.listNativeSessions(root);
  assert.equal(third.length, 1);
  assert.equal(third[0].message_count, 2);
  assert.equal(sessionsMod.getSessionCacheStats().parses, 2);
});

test("P2-15: MCP config aborts on corrupted JSON, rejects prototype pollution, and runPluginCli rejects leading dash", async (t) => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "mcp-cfg-"));
  t.after(() => fs.rmSync(tmpDir, { recursive: true, force: true }));

  const corruptPath = path.join(tmpDir, "claude.json");
  fs.writeFileSync(corruptPath, "{ not valid json");

  assert.throws(() => daemon.readJsonFileStrict(corruptPath));
  assert.throws(() =>
    daemon.addMcpServer({ name: "my-mcp", transport: "stdio", command: "node" }, corruptPath),
  );
  // Corrupted file must NOT be overwritten
  assert.equal(fs.readFileSync(corruptPath, "utf8"), "{ not valid json");

  // Prototype pollution keys rejected
  const cleanPath = path.join(tmpDir, "clean.json");
  for (const badKey of ["__proto__", "constructor", "prototype"]) {
    assert.throws(() => daemon.toggleMcpServer(badKey, true, cleanPath));
    assert.throws(() => daemon.removeMcpServer(badKey, cleanPath));
    assert.throws(() =>
      daemon.addMcpServer({ name: badKey, transport: "stdio", command: "node" }, cleanPath),
    );
  }

  // runPluginCli rejects option-injection targets starting with '-'
  await assert.rejects(
    daemon.runPluginCli({ action: "install", target: "--malicious-flag" }),
  );
});

test("P2-15: fetchJsonHttp enforces maximum response byte limit", async (t) => {
  const srv = http.createServer((_req, res) => {
    res.writeHead(200, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ big: "x".repeat(4096) }));
  });
  await new Promise((resolve) => srv.listen(0, "127.0.0.1", resolve));
  t.after(() => srv.close());
  const { port } = srv.address();

  await assert.rejects(
    daemon.fetchJsonHttp(`http://127.0.0.1:${port}/`, {}, 3000, 512),
    /exceeded 512 bytes/,
  );
});

test("auto compaction applies only to the requested CLI process and accepts preset windows", () => {
  assert.deepEqual(daemon.compactSettingsArgs(null), []);
  for (const autoCompactWindow of [300000, 400000, 500000, 600000, 1000000]) {
    assert.deepEqual(daemon.compactSettingsArgs(autoCompactWindow), [
      "--settings", JSON.stringify({ autoCompactWindow }),
    ]);
    const env = {};
    assert.equal(daemon.applyCompactWindowEnv(env, autoCompactWindow), true);
    assert.equal(env.CLAUDE_CODE_AUTO_COMPACT_WINDOW, String(autoCompactWindow));
  }
  assert.equal(daemon.compactSettingsArgs(500001), null);
  assert.equal(daemon.compactSettingsArgs("400000"), null);
  assert.deepEqual(daemon.compactSettingsArgs(undefined), []);
  const envCleared = { CLAUDE_CODE_AUTO_COMPACT_WINDOW: "400000" };
  assert.equal(daemon.applyCompactWindowEnv(envCleared, null), true);
  assert.equal(envCleared.CLAUDE_CODE_AUTO_COMPACT_WINDOW, undefined);
  assert.equal(daemon.applyCompactWindowEnv({}, 500001), false);
});

test("sessions parseSessionTranscriptRaw records cache-only usage, model, and resets at compact_boundary", () => {
  const sessions = require("./agent/sessions.js");
  const lines = [
    JSON.stringify({ type: "assistant", cwd: "/workspace/demo", message: { model: "claude-opus-4-6", usage: { input_tokens: 0, cache_read_input_tokens: 120000, cache_creation_input_tokens: 5000 }, content: [{ type: "text", text: "hi" }] } }),
  ].join("\n");
  const parsed = sessions.parseSessionTranscriptRaw(lines, "sess-1");
  assert.deepEqual(parsed.last_usage, {
    input_tokens: 0,
    cache_read_input_tokens: 120000,
    cache_creation_input_tokens: 5000,
    model: "claude-opus-4-6",
  });
  assert.equal(parsed.last_compacted_at_ms, null);

  const compactIso = "2026-12-25T08:00:00.000Z";
  const withCompact = [
    lines,
    JSON.stringify({ type: "system", subtype: "compact_boundary", timestamp: compactIso }),
  ].join("\n");
  const afterCompact = sessions.parseSessionTranscriptRaw(withCompact, "sess-1");
  assert.equal(afterCompact.last_usage, null);
  assert.equal(afterCompact.last_compacted_at_ms, Date.parse(compactIso));
});

test("OAuth token refresh detection and payload match Claude Code spec", () => {
  const now = 1_700_000_000_000;
  assert.equal(
    daemon.shouldRefreshOauthToken({ accessToken: "tok", refreshToken: "ref", expiresAt: now + 3600_000 }, now, false),
    false,
  );
  assert.equal(
    daemon.shouldRefreshOauthToken({ accessToken: "tok", refreshToken: "ref", expiresAt: now + 60_000 }, now, false),
    true,
  );
  assert.equal(
    daemon.shouldRefreshOauthToken({ accessToken: "tok", refreshToken: "ref", expiresAt: now + 3600_000 }, now, true),
    true,
  );
  assert.equal(
    daemon.shouldRefreshOauthToken({ accessToken: "tok", expiresAt: now - 1000 }, now, true),
    false,
  );
  const payload = daemon.buildOauthRefreshPayload({
    refreshToken: "rt_test",
    scopes: ["user:profile", "user:inference"],
  });
  assert.deepEqual(payload, {
    grant_type: "refresh_token",
    refresh_token: "rt_test",
    client_id: "9d1c250a-e61b-44d9-88ed-5944d1962f5e",
    scope: "user:profile user:inference",
  });
});

test("Claude opt-outs apply only to managed CLI environments, even without an env file", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "guest-privacy-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const file = path.join(root, "env.sh");
  const keys = ["DISABLE_TELEMETRY", "DISABLE_ERROR_REPORTING",
    "CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY", "DISABLE_FEEDBACK_COMMAND"];
  const before = keys.map(key => process.env[key]);
  const fallback = statusMod.loadClaudeEnv(file);
  fs.writeFileSync(file, [...keys.map(key => "export " + key + "=0"),
    "export CLAUDADDY_AGENT_TOKEN=private", "export TEST_MARKER=kept"].join("\n"));
  const cli = statusMod.loadClaudeEnv(file);
  const base = statusMod.loadRuntimeEnv(file);
  for (const key of keys) {
    assert.equal(fallback[key], "1");
    assert.equal(cli[key], "1");
    assert.equal(base[key], "0");
  }
  assert.equal(cli.CLAUDADDY_AGENT_TOKEN, undefined);
  assert.equal(base.TEST_MARKER, "kept");
  assert.equal(cli.TEST_MARKER, undefined);
  assert.deepEqual(keys.map(key => process.env[key]), before);
});

test("rejects root home and never falls back to it", () => {
  assert.equal(daemon.resolveSafeCwd("/root", { exactRoots: ["/root"], allowedRoots: [] }).ok, false);
  assert.notEqual(daemon.resolveSafeCwd(undefined).cwd, "/root");
});

test("CLI allowlist, opt-outs and settings merge preserve unrelated keys", t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "guest-settings-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const file = path.join(root, "env.sh");
  const config = path.join(root, "settings.json");
  const defaults = statusMod.loadClaudeEnv(file);
  assert.equal(defaults.DISABLE_BUG_COMMAND, "1");
  assert.equal(defaults.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC, undefined);
  fs.writeFileSync(file, ["export CLAUDADDY_MACHINE_ID=private","export CLAUDADDY_USER_AGENT=private",
    "export CLAUDADDY_VIEWPORT_W=999","export ANTHROPIC_BASE_URL=https://api.example.org",
    "unset DISABLE_TELEMETRY","export CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1"].join("\n"));
  const env = statusMod.loadClaudeEnv(file);
  assert.equal(env.ANTHROPIC_BASE_URL,"https://api.example.org");
  assert.deepEqual(Object.keys(env).filter(k => k.startsWith("CLAUDADDY_")), []);
  assert.equal(env.DISABLE_TELEMETRY, undefined);
  fs.writeFileSync(config, JSON.stringify({env:{CUSTOM:"kept"}, model:"auto"}));
  statusMod.syncClaudePrivacy(config, env);
  assert.equal(JSON.parse(fs.readFileSync(config)).env.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC, "1");
  statusMod.syncClaudePrivacy(config, defaults);
  const result = JSON.parse(fs.readFileSync(config));
  assert.equal(result.env.CUSTOM,"kept");
  assert.equal(result.model,"auto");
  assert.equal(result.env.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC, undefined);
  assert.equal(result.env.DISABLE_TELEMETRY,"1");
  fs.writeFileSync(config,"{invalid");
  assert.throws(()=>statusMod.syncClaudePrivacy(config, defaults));
  assert.equal(fs.readFileSync(config,"utf8"),"{invalid");
});

test("terminal profile filters internal exports, preserves managed CLI privacy flags", () => {
  const { execFileSync } = require("node:child_process");
  for (const name of ["install-interactive-tools.sh", "claudaddy-guest-init.sh"]) {
    const script = fs.readFileSync(path.join(__dirname, name),"utf8");
    const filter = script.split("\n").find(l=>l.includes("grep -E") && l.includes("DISABLE_TELEMETRY"));
    const pattern = filter.split("'")[1];
    const input = "export DISABLE_BUG_COMMAND=1\nunset CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC\nexport CLAUDADDY_AGENT_TOKEN=secret\nexport CLAUDADDY_MACHINE_ID=secret\n";
    const output = execFileSync("grep",["-E",pattern],{input,encoding:"utf8"});
    assert.equal(output, "export DISABLE_BUG_COMMAND=1\nunset CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC\n");
    assert.match(script,/syncClaudePrivacy\(\)/);
  }
});

test("logout account cleanup preserves other Claude config", t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "guest-account-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const file = path.join(root, "profile.json");
  fs.writeFileSync(file, JSON.stringify({oauthAccount:{name:"test"},mcpServers:{}}));
  authInstall.clearOauthAccount(file);
  assert.deepEqual(JSON.parse(fs.readFileSync(file)), {mcpServers:{}});
});

test("logout clears account before reporting status and syncs both atomic writes", async t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "logout-order-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const accountFile = path.join(dir, "account.json");
  const credentialsFile = path.join(dir, "credentials.json");
  fs.writeFileSync(accountFile, JSON.stringify({ oauthAccount: { email: "old" }, keep: true }));
  fs.writeFileSync(credentialsFile, "{}");
  const sync = t.mock.method(fs, "fsyncSync");
  t.mock.method(statusMod, "execFileAsync", async () => ({ ok: true }));
  const handlers = authInstall.createAuthInstallHandlers({
    accountFile, credentialsFile, sendJson: (_, code, body) => body,
    getAgentStatus: async () => ({
      auth_confirmed: true, logged_in: false,
      ...JSON.parse(fs.readFileSync(accountFile, "utf8")),
    }),
  });
  const result = await handlers.handleAuthLogout({});
  assert.equal(result.ok, true);
  assert.equal(result.status.oauthAccount, undefined);
  assert.equal(result.status.keep, true);
  assert.equal(fs.existsSync(credentialsFile), false);
  assert.equal(sync.mock.callCount(), 1);
  statusMod.syncClaudePrivacy(path.join(dir, "settings.json"), { DISABLE_TELEMETRY: "1" });
  assert.equal(sync.mock.callCount(), 2);
});
