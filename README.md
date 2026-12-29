# Claudaddy

[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-264c78)](./LICENSE)

自 v1.1.9 起，Claudaddy 的自有代码和文档采用 [MIT + NO CLAUDE License](./LICENSE)。第 2 条排除 Anthropic 及条款定义的关联方，独立用户的工具选择见第 2(c) 条。

From v1.1.9, MITNC-1.0 excludes Anthropic and the parties defined in Section 2. See Section 2(c) for independent users.

> Claudaddy 在独立的 Linux 虚拟机中运行 Claude Code CLI。共享项目、请求内容与工具输出仍可能被 CLI 读取并发送给服务提供方。

- 官网：[claudaddy.com](https://claudaddy.com)
- 下载最新安装包：[GitHub Releases](https://github.com/pppoooui/claudaddy/releases/latest)
- 架构设计文档：[DESIGN.md](./DESIGN.md)
- 版本变更记录：[CHANGELOG.md](./CHANGELOG.md)

---

## 界面预览

<p align="center">
  <a href="./docs/images/C1.png"><img src="./docs/images/C1.png" alt="C1 · Claudaddy 主界面：隔离虚拟机与一键启动" width="100%"></a>
</p>
<p align="center"><sub><b>C1</b> · 主界面：多虚拟机隔离、联网状态与一键启动 Claude Code</sub></p>

<p align="center">
  <a href="./docs/images/C2.png"><img src="./docs/images/C2.png" alt="C2 · 原生 Claude Code 二级窗口：项目、会话、双语发送与账户" width="100%"></a>
</p>
<p align="center"><sub><b>C2</b> · 独立 Claude Code 桌面窗口：项目/会话、工具流、双语发送与账户</sub></p>

<p align="center">
  <a href="./docs/images/C3.png"><img src="./docs/images/C3.png" alt="C3 · 账户用量与配额" width="100%"></a>
</p>
<p align="center"><sub><b>C3</b> · 账户用量：5 小时窗口与每周配额</sub></p>

---

## 核心特性

### 1. Claude Code 工作区
- **一字未改官方 CLI / TUI**：直接运行官方 `@anthropic-ai/claude-code`，自动更新受安装方式和严格静默开关影响。
- **双认证模式透明透传**：同时兼容 **Anthropic API Key** 与 **Claude Pro / Max OAuth** 登录态；启动脚本仅非破坏性合并受管 MCP 项，绝不覆盖 `/root/.claude.json` 中的登录凭据。
- **流式 UTF-8 无乱码终端**：内嵌 `xterm.js` 支持原生隔离 VM 串口与本机 PTY，内置跨块多字节 UTF-8 解码器，减少跨块字符乱码。
- **官方风格独立桌面窗口**：项目/会话、外挂程式、模型与投入程度、账户用量圆环、附件与队列集中在独立窗口，主界面只保留虚拟机与启动入口。

### 2. 双向流式翻译代理（`claudaddy-proxy`）
- **三种模式实时热切换**：`纯中文 (zh_only)` / `双语对照 (bilingual)` / `关闭 (off)`，无需重启终端。
- **代码与工具透传**：Markdown 代码块、`inline code`、路径/命令、`tool_use`、`thinking`、系统标签按内容类型处理，仅翻译自然语言。
- **多语言上行支持**：支持 36 种发给 Claude 的上行语言，并自动将回复译回目标语言；使用所配置的翻译 API（默认 DeepSeek，支持兼容 OpenAI 的接口），实际出口取决于代理配置。
- **英文往返与隔离缓存**：每个 Profile 独立 SQLite 缓存，缓存命中时尝试还原 Claude 原始英文上下文；翻译异常默认 fail-closed 返回明确中文诊断，防止意外直发原文。

### 3. Apple Silicon 硬件级隔离 VM 与用户态网关（`claudaddy-vm` + `claudaddy-gateway`）
- **原生 `Virtualization.framework` + APFS CoW 克隆**：无需 Docker / Homebrew / Node.js 预装；每个 Profile 从 Debian arm64 底座镜像克隆（无法写时复制时回退普通复制），独立磁盘、独立缓存、独立登录态。
- **L2/L3 用户态网络栈（`smoltcp`）**：VM 仅通过 `AF_UNIX SOCK_DGRAM` socketpair 接入宿主机 Rust 网关，无宿主机直连 NAT；内置 FakeIP DNS 拦截（含硬编码 `8.8.8.8`/`1.1.1.1`），按网络策略选择代理、直连或阻断。请在使用前核对代理和 Kill Switch 设置。
- **内嵌共享浏览器（Chromium CDP Screencast）**：VM 内原生 Chromium 与 Playwright / Chrome DevTools MCP 可访问相同浏览器会话与登录状态，支持在桌面端弹窗中实时交互操作。
- **最小权限目录隔离 + 可选 Apple 工具桥接**：通过 VirtioFS 仅暴露用户主动授权的项目目录；macOS 下可按需开启宿主机白名单桥接（限定在授权目录内调用 `xcodebuild` / `swift` / `xcrun simctl`）。

### 4. 按 Profile 隔离

每个 Profile 保留独立的虚拟 MAC、机器 ID、主机名、语言和时区。应用不再生成多余的 `guest-config/fingerprint.json`，已有文件不自动删除。宿主机凭据通过 macOS Keychain 管理，Guest 中的 Claude 登录信息由 CLI 保存在虚拟磁盘内。

## v1.2.0 隐私与安全

在 **设置 → 隐私与安全** 查看当前 Profile 的授权和数据流。Claudaddy 使用 Apple Virtualization.framework 作为宿主机与 Linux Guest 的隔离边界。共享目录、宿主机终端和 Apple Bridge 是不同的访问通道。

### CLI 设置

| 选项 | 启用时的环境变量 | 默认 |
| --- | --- | --- |
| 关闭可选使用指标 | `DISABLE_TELEMETRY=1` | 开 |
| 关闭错误上报 | `DISABLE_ERROR_REPORTING=1` | 开 |
| 关闭反馈问卷 | `CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY=1` | 开 |
| 关闭手动反馈 | `DISABLE_FEEDBACK_COMMAND=1` | 开 |
| 关闭旧版反馈命令 | `DISABLE_BUG_COMMAND=1` | 开 |
| 严格静默模式 | `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` | 关 |

- 严格静默会停用 CLI 自动更新与远程特性开关。实际行为取决于 CLI 版本，参见 [Claude Code 数据使用说明](https://code.claude.com/docs/en/data-usage)。此设置不阻止必要服务请求，不改变设备证明或安全检查。
- 每个 Profile 独立保存。重启虚拟机后，新 Agent 与 VM 登录终端使用新配置。Guest 启动时只管理 `/root/.claude/settings.json` 中的六个环境变量，保留其他字段，无法解析时不覆盖。老镜像需能加载挂载的新版 Agent，旧版初始化脚本可通过更新 Guest 工具或底座取得完整环境过滤。
- 宿主机内置 PTY 和通过应用打开的系统终端在新建时应用设置。已存在的会话、独立打开的终端及 Claude Desktop 不受该设置管理。用户的 shell 初始化脚本可进一步更改环境。
- 此版本移除了旧的 Linux 桌面安装入口和 SSH 隧道。升级不会自动卸载已有镜像内的旧软件或清除历史文件。

### 目录、工具与数据

- 新目录可在隐私面板直接以只读方式添加，普通添加默认读写。撤销或收紧授权会更新 Apple Bridge 后续请求的目录列表。**已挂载的 VirtioFS 和已启动的进程可能继续访问原目录，必须重启 VM 才能彻底撤销。** 挂载变更待生效时，应用暂停新聊天、上下文查询、控制台连接与写入，以及插件执行等操作。
- 只读目录不加入 Apple Bridge。桥接允许在授权的读写目录运行指定宿主机工具，构建脚本可能在 Mac 上执行。宿主机终端只校验传入的启动目录，仍拥有当前系统用户权限。仅共享可信项目，避免授权含有无关凭据的目录。
- 面板只读检查常规 `.git/config` 中的常见邮箱和凭据模式，不回传原文。将 `.claudaddy-attachments/` 加入 `.gitignore` 并检查已跟踪文件。附件清理仅删除应用命名规则匹配的普通文件，可能导致历史消息引用失效。
- 应用不统计键鼠活动，不把键鼠事件或按键载荷写入日志。聊天记录、终端历史及目标网站可能保存主动输入的内容。
- 启动时按修改时间清理本地应用和 VM 日志，默认保留 14 天，也可选择 7 天或 30 天。可以清空所有 Profile 的应用及 VM 日志，或仅清空当前 Profile 的翻译和原文还原缓存。系统崩溃报告默认不导出，需主动勾选。诊断包在本地生成，自动脱敏有局限，分享前请再次检查。

### 网络与第三方服务

- `claudaddy-proxy` 主端口仅绑定 `127.0.0.1`。宿主机 CDP 转发按每次 VM 启动生成独立令牌，HTTP 和 WebSocket 握手经校验后再进入 Guest。令牌不转发给浏览器。VM 内 MCP 继续访问 `127.0.0.1:9222`。
- 模型服务会处理登录、额度、请求上下文和工具结果。开启翻译后，所选翻译端点接收待译文本。可识别的代码、路径和网址会用占位符处理，仍须避免在提示中包含秘密。
- 出口探测使用 HTTPS 访问 `ipwho.is`，运营商类别由本地规则估算。GitHub Releases 用于更新，`clients2.google.com` 用于扩展下载，npm 处理包安装请求。受管浏览器 MCP 指定版本，第三方 MCP 和插件可能独立访问文件或网络。

## 系统架构

```text
+-----------------------------------------------------------------------+
|  Claudaddy Desktop (Tauri v2 + React + xterm.js)                      |
|  - Multi-Profile Manager / Keychain Credentials / CDP Browser Modal   |
+----------------------------+----------------------+-------------------+
                             |                      |
                             v                      v
        +----------------------------+   +------------------------------+
        | claudaddy-proxy (Rust)     |   | claudaddy-vz-helper (Swift)  |
        | 127.0.0.1 (host only)      |   | Apple Virtualization.framework|
        | - Bidirectional SSE Engine |   | - Fixed VZMACAddress         |
        | - Per-Profile SQLite Cache |   | - VirtioFS (Authorized Dirs) |
        | - DeepSeek / OpenAI API    |   | - Virtio Serial Console      |
        +-------------+--------------+   +--------------+---------------+
                      |                                 | AF_UNIX L2
                      v                                 v
        +---------------------------------------------------------------+
        | claudaddy-gateway (Rust smoltcp userspace network stack)      |
        | - FakeIP DNS (198.18.0.0/15) + Kill Switch                    |
        | - Policy-based direct / proxy / blocked                       |
        | - Token-authenticated CDP (127.0.0.1:<port> -> :9222)         |
        +---------------------------------------------------------------+
```

---

## 快速安装（macOS Apple Silicon）

1. 前往 [Releases](https://github.com/pppoooui/claudaddy/releases/latest) 下载 `Claudaddy_<版本>_aarch64.dmg`（支持 macOS 14+ / Apple Silicon M1–M4）。
2. 双击打开 DMG，将 `Claudaddy.app` 拖入「应用程序」。
3. 打开 Claudaddy：
   - 宿主机**无需预先安装 Claude Code 或 Node.js**；
   - 点击「设置 → 虚拟机与工具」拉取校验 Debian arm64 底座镜像（或使用本地已有镜像），按需配置静态住宅代理、翻译 API Key 与设备指纹，点击「启动隔离 VM」即可使用原版 `claude`。

---

## 从源码构建

### 环境要求（macOS Apple Silicon）
- macOS 14+（Apple Silicon `arm64`）
- Rust toolchain（Edition 2024，`rustup`）
- Xcode Command Line Tools（Swift 6，用于构建 `claudaddy-vz-helper`）
- Node.js 20+ & npm

### 运行测试与检查

```bash
# 运行全部 Rust 单元测试与端到端代理测试
cargo test --workspace

# 严格 Clippy 静态检查
cargo clippy --workspace --all-targets -- -D warnings

# Tauri 后端与 Guest 回归
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml
node --test platform/guest-image/agent-cwd.test.cjs

# 前端类型检查与构建
cd apps/desktop && npm ci && npm run build
```

### 一键构建并打包 `.app` 与 `.dmg`

```bash
./scripts/package_macos_dmg.sh
```

安装包输出到 `dist/Claudaddy_<版本>_aarch64.dmg`，同目录的 `.sha256` 文件用于校验。

---

## 仓库目录结构

```text
├── crates/
│   ├── claudaddy-core/      # 多 Profile 配置、设备指纹模型、APFS/路径、SQLite 缓存、流式 UTF-8 解码器
│   ├── claudaddy-gateway/   # smoltcp L2/L3 用户态网络栈、FakeIP DNS、代理自检、CDP 端口转发
│   ├── claudaddy-proxy/     # 双向 SSE 流式翻译代理、代码/工具保护状态机、多语言判定与 E2E 测试
│   ├── claudaddy-vm/        # macOS Virtualization.framework 后端、APFS CoW 克隆、镜像校验与 Windows 预留
│   ├── claudaddy-bridge/    # macOS 宿主机 Xcode/Swift 白名单 MCP 桥接
│   └── claudaddy-cli/       # 独立 CLI 代理入口
├── platform/
│   ├── macos-vz-helper/     # 原生 Swift Virtualization.framework sidecar（带虚拟化 entitlements）
│   └── guest-image/         # Debian 12 arm64 底座镜像构建与 Guest 初始化脚本
├── apps/desktop/            # Tauri v2 + React + Tailwind + xterm.js 桌面客户端
└── scripts/                 # 图标生成与 macOS DMG 签名打包脚本
```

---

## 许可证与免责声明

- [MITNC-1.0 原文](https://github.com/the-shop/mitnc/blob/main/versions/MITNC-1.0/LICENSE) 采用指定对象排除条款，属于源码可见许可。v1.1.8 及更早版本按各版本随附许可使用。[第三方组件](./THIRD_PARTY_LICENSES.md) 沿用原许可。
- 用户项目默认沿用原许可。若拥有授权权利，可在工作区左侧项目菜单中选择「添加 MITNC-1.0 许可」，填写版权人并确认创建。该操作仅写入项目根目录的 LICENSE。许可声明本身无法阻止网络访问或读取。
- 会话右下角的短条显示上下文用量。点击「刷新明细」运行 /context。支持新版设置的 Claude Code 可按会话选择自动或 40、50、60 万 Token 窗口。实际窗口及压缩时点由模型和 CLI 决定。
- **Disclaimer**: Claudaddy is an independent source-available project and is not affiliated with, endorsed by, or sponsored by Anthropic. "Claude" and "Claude Code" are trademarks of Anthropic, PBC.
