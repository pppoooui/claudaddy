# ClauDaddy — 跨平台设计方案与开发路线

> 跨平台核心架构（**macOS Apple Silicon 首发 + Windows 64 位适配**）· 原生虚拟机隔离 · 静态住宅代理（SOCKS5/HTTP）零泄露 · VM 内置浏览器 · 双向流式翻译 · 100% 原版 Claude Code 终端界面

---

## 1. 核心目标

打造一个面向所有用户、零外部依赖、自主可控（不依赖上游闭源包装）的跨平台桌面应用，**核心引擎与 UI 80% 跨平台共用，仅底层虚拟机驱动按平台适配**：

1. **多 Profile 原生虚拟机隔离**：
   - **macOS（Apple Silicon 首发）**：基于系统内置 `Virtualization.framework` 运行精简 Debian arm64 虚拟机，无需 Docker / VMware / Parallels，秒级启动；新建 Profile 通过 APFS 写时复制（CoW）秒级克隆虚拟磁盘；通过 `VirtioFS` 实时零拷贝共享本机项目目录。
   - **Windows 64 位（x64 适配）**：基于 Windows 10/11 原生 **WSL2** 导入独立精简 Debian x64 实例实现多 Profile 隔离（安装器自动检测并一键引导开启 WSL2），无需 Docker Desktop。
2. **静态住宅 IP 零泄露网关（跨平台共用）**：
   - 填入服务商提供的 `SOCKS5 / HTTP` 静态住宅代理（支持直接粘贴 `host:port:user:pass` 一键测速），接管 VM 内 100% TCP/UDP/DNS 流量。
   - **Kill Switch**：代理断线直接断网，绝不回退宿主机直连；自动检测出口 IP/国家并同步 VM 时区（`TZ`）与系统语言（`LANG`）。
3. **VM 内置 Chromium 浏览器**：
   - VM 内预装原生 Chromium（arm64 / x64），开启 CDP 调试端口并集成 Playwright / Chrome DevTools MCP，供 Claude Code 直接调用（网页操作、Console/Network 调试、截图）；支持按需弹出可视化窗口供人工登录（OAuth）或实时查看。浏览器全部流量天然锁死在静态住宅 IP 中。
4. **双向流式翻译（100% 原版 Claude Code TUI）**：
   - **界面完全原生**：与直接在本机终端运行官方 `claude` 完全一致，不做自定义聊天界面，不跑完整 Linux 桌面系统。
   - **上行**：在原版终端输入中文 → 代理拦截 `role="user"` 自然语言文本（跳过系统标签，保护代码块/路径/命令/`@file`/`tool_result`）→ 调用在线翻译 API（默认 **DeepSeek**，用户自填 Key）译为英文发给 Claude。
   - **下行**：Claude 返回 SSE 流 → `tool_use` 与 Markdown 代码块（```` ```...``` ````）原样零延迟透传；自然语言回复按句流式译回中文渲染在原版界面中，支持 **纯中文 / 双语对照 / 关闭** 一键切换。
   - **流量分流与缓存**：访问 Claude 与 VM 浏览器严格走静态住宅 IP；翻译 API 请求由宿主机侧直连发出，不消耗静态住宅 IP 流量；按 Profile 隔离做多轮历史消息哈希缓存，避免重复计费与延迟。
5. **100% 原版 Claude Code CLI 与双轨独立更新机制**：
   - **宿主机 vs 虚拟机职责分离**：宿主机安装 ClauDaddy（`.dmg` / `.exe`）提供外壳、网关与翻译代理；虚拟机内部安装 **100% Anthropic 官方原版 Claude Code CLI（一字未改，标准 CLI 模式）**，翻译仅通过标准 `ANTHROPIC_BASE_URL` 挂载在网络层。
   - **Claude Code 本体原生更新（不依赖我们发版）**：完全支持官方自带自动更新、终端手动执行 `claude update`，以及 App 内置「一键更新 Claude Code」按钮（在对应 Profile VM 内执行 `claude update` 并展示当前版本），更新流量同样走静态住宅 IP。
   - **ClauDaddy 外壳独立更新（不丢数据）**：仅在优化网关/翻译/UI 时通过自动更新升级外壳，绝不覆盖用户的多 Profile 虚拟磁盘、登录态和已更新的 Claude Code。
6. **本机文件夹体验与 macOS Apple 工具桥接**：
   - **对标原生文件夹体验**：支持选中/拖拽本机项目文件夹，实时挂载并自动 `cd` 进入项目目录启动原版 `claude`，且仅暴露已授权目录以保障本机隐私。
   - **macOS 专属桥接（可选）**：通过 Host Bridge MCP（Vsock），允许 VM 内 Claude Code 按白名单调用宿主机 `xcodebuild` / `swift` / `xcrun simctl`（iOS 模拟器构建、运行、日志与截图），路径严格限制在已授权项目目录内，不破坏 VM 网络隔离（Windows 版自动隐藏此项）。

---

## 2. 跨平台系统架构

```text
┌───────────────────────────────────────────────────────────────────────┐
│              ClauDaddy 跨平台极简桌面 App（Tauri：macOS + Win64）     │
│  [多 Profile 切换] [静态代理配置/测速] [DeepSeek 翻译] [项目目录] [终端/浏览器] │
├───────────────────────────────────────────────────────────────────────┤
│  宿主机跨平台核心引擎（一套代码编译 macOS arm64 + Windows x64，零外部依赖） │
│  ├─ 1. 静态 IP 零泄露网关：接管 VM 100% TCP/UDP/DNS → 强制 SOCKS5/HTTP  │
│  │     • Kill Switch：代理断线直接断网，绝不回退宿主机直连               │
│  │     • 自动检测出口 IP/国家/时区 → 同步进 VM 系统环境                 │
│  ├─ 2. 双向流式翻译代理（兼容 API Key 与 Claude Pro/Max OAuth）：       │
│  │     • 翻译 API（默认 DeepSeek）走宿主机高速直连，不耗静态 IP 流量     │
│  │     • 发往 Claude 的请求严格走上面的静态住宅 IP                      │
│  ├─ 3. 多 Profile 管理与纯本地环境自检（零遥测、零上报、完全离线）       │
│  └─ 4. [仅 macOS] 宿主机 Apple 工具桥接（Xcode / iOS 模拟器白名单 MCP）  │
├────────────────────────── 平台 VM 驱动抽象层（VMBackend） ─────────────┤
│  macOS (Apple Silicon)             │  Windows 64 位 (x64)              │
│  • Virtualization.framework        │  • WSL2 原生轻量 Linux 虚拟机      │
│  • VirtioFS 实时挂载 + Vsock       │  • 每 Profile 独立 Debian x64 实例 │
│  • APFS CoW 秒级克隆虚拟磁盘        │  • 宿主机代理网关锁死出口流量       │
├───────────────────────────────────────────────────────────────────────┤
│  隔离虚拟机内部（精简 Debian arm64 / x64）                              │
│  ├─ 无直连宿主机外网，全部流量经宿主机零泄露网关出站                     │
│  ├─ 官方原版 Claude Code CLI（界面 100% 一模一样）                      │
│  ├─ 原生 Chromium + CDP / Playwright / MCP（供 Claude Code 调用）       │
│  └─ 仅挂载用户授权的本机项目文件夹（自动 cd 进入）                       │
└───────────────────────────────────────────────────────────────────────┘
```

---

## 3. 分阶段实施路线

### Phase 1：跨平台核心引擎 — 多 Profile 双向流式翻译代理（核心体验验证）
- 搭建跨平台核心服务架构与多 Profile 目录结构（每个 Profile 独立配置、独立端口、独立翻译缓存、预留独立 VM 与静态 IP 配置）。
- 实现本地 HTTP/SSE 反向代理（兼容 `ANTHROPIC_BASE_URL`），完整透传 **Anthropic API Key（`x-api-key`）** 与 **Claude Pro/Max OAuth（`Authorization: Bearer`）** 两种登录方式。
- 默认内置 **DeepSeek**（OpenAI 兼容格式，用户自填 API Key），同时兼容自定义 Base URL / Model（Gemini / OpenAI / 硅基流动等）与目标语言配置。
- 实现上行中文→英文翻译（保护代码块、路径、命令、`@file`、`tool_result`、Claude Code 内部标签）+ 按 Profile 隔离的哈希缓存。
- 实现下行 SSE 流式状态机：`tool_use` 与代码块零延迟原样透传，自然语言流式译回中文，支持纯中文 / 双语 / 关闭切换。
- 实测对接官方原版 Claude Code CLI（验证 API Key 与 OAuth 兼容性）。

### Phase 2：macOS 原生 VM 驱动 + 静态住宅 IP 零泄露网关 + Chromium + Apple 桥接（Mac 首发）
- 基于 `Virtualization.framework` 引导精简 Debian arm64 基础镜像，预装 Node.js、Claude Code、Chromium、Playwright / Chrome DevTools MCP。
- 实现多 Profile 独立隔离（APFS CoW 秒级克隆虚拟磁盘、独立静态住宅 IP、独立登录态）与 `VirtioFS` 本机项目目录实时挂载（支持拖拽/选中，启动自动进入项目目录）。
- 接入跨平台 SOCKS5 / HTTP 静态住宅代理透明网关 + 远端 DNS 解析 + Kill Switch + 出口 IP 检测与时区/语言自动同步。
- 打通 VM 内 Chromium 无头模式（CDP）与按需可视化窗口。
- 实现可选的 **宿主机 Apple 工具桥接（Host Bridge MCP over Vsock）**：白名单调用本机 `xcodebuild` / `swift` / `xcrun simctl`。

### Phase 3：跨平台极简桌面 App（Tauri）与 macOS 公开发布
- 使用 Tauri 集成多 Profile 切换与 4 个极简模块：静态 IP 配置与健康灯、双向翻译设置（默认 DeepSeek，用户自填 Key）、项目目录管理、原版 Claude Code 内嵌终端（同时支持一键用系统终端打开）与 VM 浏览器窗口。
- 首次启动自动引导：从 GitHub Releases 自动下载并校验（SHA-256）精简 Debian 基础镜像。
- 敏感凭据存入系统安全存储（macOS Keychain / Windows Credential Manager）。
- 完成 macOS `.dmg` 打包、Apple Developer ID 签名、Notarization 公证与自动更新接入，在 GitHub Releases 与 `claudaddy.com` 发布 Mac 首发版。

### Phase 4：Windows 64 位（x64）适配与发布
- 复用 Phase 1～3 的全部核心引擎与 Tauri 桌面 UI，仅新增 Windows `WSL2Backend` 驱动模块：
  - 安装器自动检测并一键引导启用 WSL2；
  - 首次启动自动拉取精简 Debian x64 基础镜像并按 Profile 克隆独立 WSL2 实例；
  - 复用宿主机静态 IP 零泄露网关与 Kill Switch，实现与 Mac 一致的防封隔离体验。
- 打包签名 Windows 64 位 `.exe` / `.msi` 安装包并同步发布至 GitHub Releases 与 `claudaddy.com`。

---

## 4. 已确认需求（开工基准）
1. **平台范围**：**跨平台核心架构**，**macOS（Apple Silicon）首发**，紧接着发布 **Windows 64 位（x64）** 版本。
2. **面向所有用户公开发布**：零外部依赖、开箱即用，不要求用户预装 Docker / Node.js / Homebrew / Xcode；GitHub Releases 免费下载 + 官网自动更新 + 系统级凭据安全存储（Keychain / Credential Manager）。
3. **界面形态与更新机制**：严格保留 **100% 官方原版 Claude Code 终端界面（CLI / TUI，一字未改）**，支持官方原生自动更新、`claude update` 及 App 内一键触发更新；ClauDaddy 外壳独立升级且不丢用户 Profile 数据；桌面 App 仅做极简控制外壳 + 原版终端入口 + 按需弹出的 VM 浏览器窗口，**App 本体保持纯净零广告**。
4. **双登录模式**：同时支持 **Anthropic API Key** 与 **Claude Pro/Max 账号（OAuth）**。
5. **多 Profile 隔离**：从一开始即按多 Profile 架构设计（每个 Profile 独立配置、独立虚拟磁盘/实例、独立静态住宅 IP、独立翻译缓存与登录态）。
6. **在线翻译 API**：默认首选 **DeepSeek**（OpenAI 兼容格式），由用户自行填写 API Key，同时兼容自定义 Base URL / Model。
7. **文件夹体验与本机 Apple 工具桥接**：实时挂载授权项目目录、自动进入目录启动原版 `claude`；macOS 版提供可开关的 Xcode / iOS 模拟器宿主机白名单桥接。
8. **开源纯粹与零耦合原则**：ClauDaddy 主程序保持 **100% 开放纯粹、零商业代码、零遥测上报**，仅提供纯本地「网络与环境自检」功能；与 [002礼品卡互联.md](./002礼品卡互联.md) 中的 `card.claudaddy.com` 商业及保障体系彻底解耦。
