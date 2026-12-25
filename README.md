# Claudaddy

[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-264c78)](./LICENSE)

自 v1.1.9 起，Claudaddy 的自有代码和文档采用 [MIT + NO CLAUDE License](./LICENSE)。第 2 条排除 Anthropic 及条款定义的关联方，独立用户的工具选择见第 2(c) 条。

From v1.1.9, MITNC-1.0 excludes Anthropic and the parties defined in Section 2. See Section 2(c) for independent users.

> 完全模拟外国本地人使用 Claude Code。当地机器指纹、当地语言输入输出跟 Claude 一致；只差使用习惯这部分需要用户注意，其它全模拟。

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

### 1. 100% 官方原版 Claude Code 体验
- **一字未改官方 CLI / TUI**：直接运行官方 `@anthropic-ai/claude-code`，完整支持原生 `claude update` 自动更新。
- **双认证模式透明透传**：同时兼容 **Anthropic API Key** 与 **Claude Pro / Max OAuth** 登录态；启动脚本仅非破坏性合并受管 MCP 项，绝不覆盖 `/root/.claude.json` 中的登录凭据。
- **流式 UTF-8 无乱码终端**：内嵌 `xterm.js` 支持原生隔离 VM 串口与本机 PTY，内置跨块多字节 UTF-8 解码器，彻底杜绝中文/Emoji 断字乱码。
- **官方风格独立桌面窗口**：项目/会话、外挂程式、模型与投入程度、账户用量圆环、附件与队列集中在独立窗口，主界面只保留虚拟机与启动入口。

### 2. 双向流式翻译代理（`claudaddy-proxy`）
- **三种模式实时热切换**：`纯中文 (zh_only)` / `双语对照 (bilingual)` / `关闭 (off)`，无需重启终端。
- **代码与工具零延迟原样透传**：Markdown 代码块、`inline code`、路径/命令、`tool_use`、`thinking`、系统标签零缓冲透传，仅翻译自然语言。
- **多语言上行支持**：支持 36 种发给 Claude 的上行语言，并自动将回复译回目标语言；宿主机直连翻译 API（默认 DeepSeek，兼容任意 OpenAI 协议接口），不消耗静态住宅 IP 流量。
- **无损英文往返与隔离缓存**：每个 Profile 独立 SQLite 缓存，多轮对话回传时无损还原 Claude 原始英文上下文；翻译异常默认 fail-closed 返回明确中文诊断，防止意外直发原文。

### 3. Apple Silicon 硬件级隔离 VM 与零泄露网关（`claudaddy-vm` + `claudaddy-gateway`）
- **原生 `Virtualization.framework` + APFS CoW 克隆**：无需 Docker / Homebrew / Node.js 预装；每个 Profile 从公共 Debian 12 arm64 底座镜像瞬间写时复制克隆，独立磁盘、独立缓存、独立登录态。
- **L2/L3 零泄露用户态网络栈（`smoltcp`）**：VM 仅通过 `AF_UNIX SOCK_DGRAM` socketpair 接入宿主机 Rust 网关，无宿主机直连 NAT；内置 FakeIP DNS 拦截（含硬编码 `8.8.8.8`/`1.1.1.1`），强制全部 TCP 走指定 SOCKS5 / HTTP 静态住宅代理，支持 **Kill Switch 断线即断网**。
- **内嵌共享浏览器（Chromium CDP Screencast）**：VM 内原生 Chromium 与 Playwright / Chrome DevTools MCP 共享同一静态住宅 IP 与登录 Cookie，支持在桌面端弹窗中实时交互操作。
- **最小权限目录隔离 + 可选 Apple 工具桥接**：通过 VirtioFS 仅暴露用户主动授权的项目目录；macOS 下可按需开启宿主机白名单桥接（限定在授权目录内调用 `xcodebuild` / `swift` / `xcrun simctl`）。

### 4. 按 Profile 独立的完整设备指纹体系
- 每个 Profile 独立生成并持久化：
  - **Virtio 虚拟网卡固定单播 MAC 地址**（通过 Apple `VZMACAddress` 注入）
  - 独立 **`hostname`**、**`/etc/machine-id`**
  - 地区对齐的 **IANA 时区**、**POSIX UTF-8 Locale**、`Accept-Language`、`navigator.languages`
  - 清洁桌面 **`User-Agent`**（自动剔除 `HeadlessChrome`）、Client Hints、视口分辨率与 DPR
  - 原生禁用 WebRTC 非代理 UDP 泄露与 `AutomationControlled`（`navigator.webdriver === false`）
- **安全护栏**：代理测速不会静默改写时区；任意路径切换到 UTC+8 时区均强制触发**两次确认**。
- **零遥测 & 系统级密钥存储**：敏感 API Key 与代理凭据仅存入 macOS Keychain（`com.claudaddy.desktop`），拒绝明文回退落盘；App 无任何统计上报。

---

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
        | 127.0.0.1 / 10.200.0.1     |   | Apple Virtualization.framework|
        | - Bidirectional SSE Engine |   | - Fixed VZMACAddress         |
        | - Per-Profile SQLite Cache |   | - VirtioFS (Authorized Dirs) |
        | - DeepSeek / OpenAI API    |   | - Virtio Serial Console      |
        +-------------+--------------+   +--------------+---------------+
                      |                                 | AF_UNIX L2
                      v                                 v
        +---------------------------------------------------------------+
        | claudaddy-gateway (Rust smoltcp Zero-Leak Network Stack)      |
        | - FakeIP DNS (198.18.0.0/15) + Kill Switch                    |
        | - 100% Static Residential SOCKS5/HTTP Tunnel                  |
        | - Host->Guest CDP Port Forward (127.0.0.1:<port> -> :9222)    |
        +---------------------------------------------------------------+
```

---

## 快速安装（macOS Apple Silicon）

1. 前往 [Releases](https://github.com/pppoooui/claudaddy/releases/latest) 下载 `Claudaddy_<版本>_aarch64.dmg`（支持 macOS 14+ / Apple Silicon M1–M4）。
2. 双击打开 DMG，将 `Claudaddy.app` 拖入「应用程序」。
3. 打开 Claudaddy：
   - 宿主机**无需预先安装 Claude Code 或 Node.js**；
   - 点击「设置 → 虚拟机与浏览器 MCP」拉取校验 Debian arm64 底座镜像（或使用本地已有镜像），按需配置静态住宅代理、翻译 API Key 与设备指纹，点击「启动隔离 VM」即可使用原版 `claude`。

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

# 前端类型检查与构建
cd apps/desktop && npm ci && npm run build
```

### 一键构建并打包 `.app` 与 `.dmg`

```bash
./scripts/package_macos_dmg.sh
```

打包产物与 SHA-256 校验文件位于 `dist/Claudaddy_1.1.7_aarch64.dmg`。

---

## 仓库目录结构

```text
├── crates/
│   ├── claudaddy-core/      # 多 Profile 配置、设备指纹模型、APFS/路径、SQLite 缓存、流式 UTF-8 解码器
│   ├── claudaddy-gateway/   # smoltcp L2/L3 零泄露用户态网络栈、FakeIP DNS、代理自检、CDP 端口转发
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
