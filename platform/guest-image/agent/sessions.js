"use strict";

const fs = require("fs");
const path = require("path");

const CLAUDE_PROJECTS_DIR = "/root/.claude/projects";

// Cache keyed by fullPath -> { mtimeMs, size, summary }
const sessionSummaryCache = new Map();
let totalSessionParses = 0;

function clearSessionSummaryCache() {
  sessionSummaryCache.clear();
  totalSessionParses = 0;
}

function getSessionCacheStats() {
  return {
    entries: sessionSummaryCache.size,
    parses: totalSessionParses,
  };
}

function extractTextFromContent(content) {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  const parts = [];
  for (const blk of content) {
    if (!blk || typeof blk !== "object") continue;
    if (blk.type === "text" && typeof blk.text === "string") {
      parts.push(blk.text);
    }
  }
  return parts.join("\n").trim();
}

function summarizeTitle(text) {
  const cleaned = String(text || "")
    .replace(/<[^>]+>/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  if (!cleaned) return "新工作会话";
  return cleaned.length > 56 ? `${cleaned.slice(0, 56)}…` : cleaned;
}

function parseSessionSummary(raw, sessionId, direntName, mtimeMs) {
  totalSessionParses += 1;
  let cwd = "";
  let firstTitle = "";
  let messageCount = 0;

  for (const line of raw.split("\n")) {
    if (!line.trim()) continue;
    let rec;
    try {
      rec = JSON.parse(line);
    } catch {
      continue;
    }
    if (!cwd && typeof rec.cwd === "string" && rec.cwd) {
      cwd = rec.cwd;
    }
    if (rec.type === "user" && !rec.isMeta && rec.message) {
      const text = extractTextFromContent(rec.message.content);
      if (text && !text.startsWith("[Request interrupted")) {
        messageCount += 1;
        if (!firstTitle) firstTitle = summarizeTitle(text);
      }
    } else if (rec.type === "assistant" && rec.message) {
      messageCount += 1;
    }
  }

  if (messageCount === 0) return null;

  const projectName = cwd
    ? path.basename(cwd) || cwd
    : direntName.replace(/^-workspace-/, "") || "工作区";

  return {
    session_id: sessionId,
    title: firstTitle || "工作会话",
    cwd: cwd || "/workspace",
    project_name: projectName,
    updated_at_ms: Math.floor(mtimeMs),
    message_count: messageCount,
  };
}

async function listNativeSessions(projectsDir = CLAUDE_PROJECTS_DIR) {
  const sessions = [];
  let projectDirs = [];
  try {
    projectDirs = await fs.promises.readdir(projectsDir, { withFileTypes: true });
  } catch {
    return sessions;
  }

  const dirPrefix = projectsDir.endsWith(path.sep) ? projectsDir : `${projectsDir}${path.sep}`;
  const seenPaths = new Set();

  for (const dirent of projectDirs) {
    if (!dirent.isDirectory()) continue;
    const pDir = path.join(projectsDir, dirent.name);
    let files = [];
    try {
      files = await fs.promises.readdir(pDir);
    } catch {
      continue;
    }

    for (const file of files) {
      if (!file.endsWith(".jsonl") || file.startsWith("agent-")) continue;
      const fullPath = path.join(pDir, file);
      let stat;
      try {
        stat = await fs.promises.stat(fullPath);
      } catch {
        continue;
      }
      if (!stat.isFile() || stat.size < 20) continue;

      seenPaths.add(fullPath);
      const cached = sessionSummaryCache.get(fullPath);
      let summary;
      if (cached && cached.mtimeMs === stat.mtimeMs && cached.size === stat.size) {
        summary = cached.summary;
      } else {
        const sessionId = file.slice(0, -6);
        try {
          const raw = await fs.promises.readFile(fullPath, "utf8");
          summary = parseSessionSummary(raw, sessionId, dirent.name, stat.mtimeMs);
          sessionSummaryCache.set(fullPath, {
            mtimeMs: stat.mtimeMs,
            size: stat.size,
            summary,
          });
        } catch {
          continue;
        }
      }

      if (summary) {
        sessions.push(summary);
      }
    }
  }

  // Evict cache entries for deleted files under this projectsDir
  for (const key of sessionSummaryCache.keys()) {
    if (key.startsWith(dirPrefix) && !seenPaths.has(key)) {
      sessionSummaryCache.delete(key);
    }
  }

  sessions.sort((a, b) => b.updated_at_ms - a.updated_at_ms);
  return sessions.slice(0, 80);
}

function findSessionFile(sessionId) {
  if (!/^[a-zA-Z0-9_-]{4,128}$/.test(sessionId)) return null;
  if (!fs.existsSync(CLAUDE_PROJECTS_DIR)) return null;
  try {
    for (const dirent of fs.readdirSync(CLAUDE_PROJECTS_DIR, { withFileTypes: true })) {
      if (!dirent.isDirectory()) continue;
      const candidate = path.join(CLAUDE_PROJECTS_DIR, dirent.name, `${sessionId}.jsonl`);
      if (fs.existsSync(candidate)) return candidate;
    }
  } catch {
    return null;
  }
  return null;
}

function countLines(str) {
  if (typeof str !== "string" || !str.length) return 0;
  return str.split("\n").length;
}

function capToolText(str, maxLen = 1600) {
  const s = String(str || "");
  if (s.length <= maxLen) return s;
  return `${s.slice(0, maxLen)}\n…（已截断，共 ${s.length} 字符）`;
}

function normalizeToolSummary(name, input) {
  const inp = input && typeof input === "object" ? input : {};
  const filePath = inp.file_path || inp.path || inp.notebook_path || "";
  const baseName = filePath ? path.basename(String(filePath)) : "";
  let added = 0;
  let removed = 0;
  let label = name;
  let detail = "";

  if (name === "Write") {
    const content = typeof inp.content === "string" ? inp.content : "";
    added = countLines(content);
    label = baseName ? `已建立 ${baseName}` : "已写入文件";
    detail = [
      filePath ? `路径：${filePath}` : "",
      content ? capToolText(content) : "",
    ]
      .filter(Boolean)
      .join("\n\n");
  } else if (name === "Edit") {
    const oldText = typeof inp.old_string === "string" ? inp.old_string : "";
    const newText = typeof inp.new_string === "string" ? inp.new_string : "";
    added = countLines(newText);
    removed = countLines(oldText);
    label = baseName ? `已编辑 ${baseName}` : "已编辑文件";
    detail = [
      filePath ? `路径：${filePath}` : "",
      oldText || newText
        ? `--- 原内容 ---\n${capToolText(oldText)}\n+++ 新内容 +++\n${capToolText(newText)}`
        : "",
    ]
      .filter(Boolean)
      .join("\n\n");
  } else if (name === "MultiEdit" && Array.isArray(inp.edits)) {
    const diffs = [];
    for (let i = 0; i < inp.edits.length; i += 1) {
      const ed = inp.edits[i] || {};
      const oldText = typeof ed.old_string === "string" ? ed.old_string : "";
      const newText = typeof ed.new_string === "string" ? ed.new_string : "";
      added += countLines(newText);
      removed += countLines(oldText);
      if (oldText || newText) {
        diffs.push(
          `--- 修改 ${i + 1} · 原内容 ---\n${capToolText(oldText, 900)}\n+++ 修改 ${i + 1} · 新内容 +++\n${capToolText(newText, 900)}`,
        );
      }
    }
    label = baseName ? `已编辑 ${baseName}` : "已批量编辑文件";
    detail = [filePath ? `路径：${filePath}` : "", ...diffs].filter(Boolean).join("\n\n");
  } else if (name === "Bash") {
    const cmd = String(inp.command || "").trim();
    label = inp.description ? `已执行：${inp.description}` : "已执行终端指令";
    detail = cmd ? `$ ${capToolText(cmd, 800)}` : "";
  } else if (name === "Read") {
    label = baseName ? `已读取 ${baseName}` : "已读取文件";
    detail = filePath;
  } else if (name === "Glob" || name === "Grep" || name === "LS") {
    label = `已检索 ${inp.pattern || inp.path || "工作区"}`;
    detail = inp.path || "";
  } else if (name === "TodoWrite") {
    label = "已更新任务清单";
  } else if (name.startsWith("mcp__")) {
    label = `已调用工具 ${name.replace(/^mcp__/, "")}`;
    detail = JSON.stringify(inp).slice(0, 160);
  } else {
    detail = JSON.stringify(inp).slice(0, 160);
  }

  return { label, detail, file_path: filePath, added, removed };
}

function loadSessionTranscript(sessionId) {
  const file = findSessionFile(sessionId);
  if (!file) return null;
  const raw = fs.readFileSync(file, "utf8");
  return parseSessionTranscriptRaw(raw, sessionId);
}

function parseSessionTranscriptRaw(raw, sessionId) {
  const items = [];
  let lastUsage = null;
  let lastCompactedAtMs = null;
  const toolIndexById = new Map();
  let todos = [];
  let cwd = "/workspace";

  for (const line of raw.split("\n")) {
    if (!line.trim()) continue;
    let rec;
    try {
      rec = JSON.parse(line);
    } catch {
      continue;
    }
    if (typeof rec.cwd === "string" && rec.cwd) cwd = rec.cwd;
    if (rec.type === "system" && rec.subtype === "compact_boundary") {
      lastUsage = null;
      if (typeof rec.timestamp === "string") {
        const parsedTs = Date.parse(rec.timestamp);
        if (Number.isFinite(parsedTs) && parsedTs > 0) lastCompactedAtMs = parsedTs;
      } else if (typeof rec.timestamp === "number" && Number.isFinite(rec.timestamp) && rec.timestamp > 0) {
        lastCompactedAtMs = rec.timestamp;
      }
    }
    if (rec.type === "assistant" && !rec.isSidechain && rec.message?.usage) {
      const inputTokens = Number(rec.message.usage.input_tokens) || 0;
      const cacheRead = Number(rec.message.usage.cache_read_input_tokens) || 0;
      const cacheCreate = Number(rec.message.usage.cache_creation_input_tokens) || 0;
      if (inputTokens + cacheRead + cacheCreate > 0) {
        lastUsage = {
          input_tokens: inputTokens,
          cache_read_input_tokens: cacheRead,
          cache_creation_input_tokens: cacheCreate,
          model: typeof rec.message.model === "string" ? rec.message.model : undefined,
        };
      }
    }

    if (rec.type === "user" && !rec.isMeta && rec.message) {
      const content = rec.message.content;
      if (typeof content === "string" && content.trim()) {
        items.push({
          id: rec.uuid || `u-${items.length}`,
          role: "user",
          kind: "text",
          text: content.trim(),
        });
      } else if (Array.isArray(content)) {
        const textParts = [];
        for (const blk of content) {
          if (!blk || typeof blk !== "object") continue;
          if (blk.type === "text" && blk.text) {
            textParts.push(blk.text);
          } else if (blk.type === "tool_result" && blk.tool_use_id) {
            const idx = toolIndexById.get(blk.tool_use_id);
            if (idx !== undefined && items[idx]) {
              const out =
                typeof blk.content === "string"
                  ? blk.content
                  : extractTextFromContent(blk.content);
              items[idx].result_preview = out.slice(0, 600);
              items[idx].is_error = Boolean(blk.is_error);
              items[idx].done = true;
            }
          }
        }
        const merged = textParts.join("\n").trim();
        if (merged) {
          items.push({
            id: rec.uuid || `u-${items.length}`,
            role: "user",
            kind: "text",
            text: merged,
          });
        }
      }
    } else if (rec.type === "assistant" && rec.message && Array.isArray(rec.message.content)) {
      for (const blk of rec.message.content) {
        if (!blk || typeof blk !== "object") continue;
        if (blk.type === "thinking" && blk.thinking) {
          items.push({
            id: `${rec.uuid || items.length}-th-${items.length}`,
            role: "assistant",
            kind: "thinking",
            text: String(blk.thinking),
          });
        } else if (blk.type === "text" && blk.text && blk.text.trim()) {
          items.push({
            id: `${rec.uuid || items.length}-tx-${items.length}`,
            role: "assistant",
            kind: "text",
            text: String(blk.text),
          });
        } else if (blk.type === "tool_use") {
          if (blk.name === "TodoWrite" && blk.input && Array.isArray(blk.input.todos)) {
            todos = blk.input.todos.map((t) => ({
              content: String(t.content || t.activeForm || ""),
              status: String(t.status || "pending"),
            }));
          }
          const summary = normalizeToolSummary(blk.name || "Tool", blk.input);
          const itemIdx = items.length;
          items.push({
            id: blk.id || `tool-${itemIdx}`,
            role: "assistant",
            kind: "tool",
            tool_name: blk.name || "Tool",
            label: summary.label,
            detail: summary.detail,
            file_path: summary.file_path,
            added: summary.added,
            removed: summary.removed,
            done: true,
            is_error: false,
            result_preview: "",
          });
          if (blk.id) toolIndexById.set(blk.id, itemIdx);
        }
      }
    }
  }

  return {
    session_id: sessionId,
    cwd,
    items,
    todos,
    last_usage: lastUsage,
    last_compacted_at_ms: lastCompactedAtMs,
  };
}

function deleteSession(sessionId) {
  const file = findSessionFile(sessionId);
  if (!file) return { ok: false, notFound: true };
  fs.unlinkSync(file);
  sessionSummaryCache.delete(file);
  return { ok: true, deleted: sessionId };
}

module.exports = {
  listNativeSessions,
  findSessionFile,
  loadSessionTranscript,
  parseSessionTranscriptRaw,
  deleteSession,
  normalizeToolSummary,
  clearSessionSummaryCache,
  getSessionCacheStats,
};
