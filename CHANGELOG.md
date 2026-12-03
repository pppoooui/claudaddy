# Changelog

All notable changes to **ClauDaddy** will be documented in this file.

## [v1.1.2] - 2026-12-03

### Highlights
- **全品牌与标识统一为 ClauDaddy (`com.claudaddy.*`)**：对齐官方域名 `claudaddy.com`，统一 macOS Bundle ID（`com.claudaddy.desktop`）、Keychain 服务名、数据目录（`com.claudaddy.ClauDaddy`）、全部 Rust crates、Swift 虚拟化助手及 Guest 服务名称。
- **按 Profile 独立的完整设备指纹体系**：
  - 支持通过 Apple `VZMACAddress` 注入每 Profile 固定单播 Virtio 网卡 MAC。
  - Guest 启动自动对齐独立 `hostname`、`/etc/machine-id`、标准 IANA 时区、预生成 11 套 UTF-8 Locale 与清洁桌面 `User-Agent`（自动剔除 `HeadlessChrome`）。
  - Chromium 启动与 Tauri CDP 会话在导航前注入完整指纹覆盖（时区、Locale、`Accept-Language`、无 `;q=` 污染的 `navigator.languages`、Client Hints、视口/DPR、`navigator.webdriver=false`、禁用 WebRTC 非代理 UDP）。
  - 前端新增「设备指纹与地区参数」配置面板与「按测速出口套用推荐指纹」入口；任意路径切入 UTC+8 时区均强制两次确认。

### Fixes & Improvements
- **非破坏性 `/root/.claude.json` 合并**：Guest 启动不再覆盖原有 `/root/.claude.json`，完整保留 `oauthAccount`、`hasCompletedOnboarding`、`projects` 与用户自定义 MCP。
- **多语言双向翻译修复**：完善英/日/韩上行与下行脚本判定，日文假名与韩文谚文回复稳定译回目标语言；保留 fail-closed `502 translation_error` 并提供明确中文诊断提示。
- **流式 UTF-8 解码器**：在 VM 串口与本机 PTY 引入 `Utf8StreamDecoder`，修复多字节中文/Emoji 跨读取边界乱码。
- **终端与设置交互优化**：修复切换项目目录重置终端会话的问题；首屏 VM 未运行时提供一键「启动隔离 VM」与「配置代理与指纹」操作栏；修复设置保存按钮布局与 `install-interactive-tools.sh` Node 22 安装脚本。
