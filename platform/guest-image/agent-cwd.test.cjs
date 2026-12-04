const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { resolveChatCwd } = require("./claudaddy-agent-daemon");

test("explicit cwd must identify the requested guest directory", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "guest-cwd-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const file = path.join(root, "file");
  fs.writeFileSync(file, "");
  for (const cwd of [path.join(root, "missing"), file, ""]) {
    assert.equal(resolveChatCwd(cwd).ok, false);
  }
  assert.deepEqual(resolveChatCwd(root), { ok: true, cwd: root });
  assert.equal(resolveChatCwd(undefined).ok, true);
});
