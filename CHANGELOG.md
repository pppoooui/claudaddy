# Changelog

All notable changes to **Claudaddy** will be documented in this file.

## [v1.1.8] - 2026-12-14

### 安全与隔离
- 收紧虚拟机出站连接与 Kill Switch 策略，为代理控制接口、账户凭据和诊断日志补充保护。
- 加强共享目录、附件和 Apple Host Bridge 的路径与权限校验。配置写入与 VM 启停增加并发保护。
- Guest 端更新 Agent 鉴权和服务管理，并默认以独立低权限用户启动 Chromium。

### 稳定性
- 改善代理切换失败后的状态恢复，限制代理停机等待，修复翻译流、会话切换、测速结果和浏览器连接的状态问题。
- 更新签名清单校验、下载大小限制和安装回滚流程。改善镜像校验、Guest 工具安装和诊断导出。

### 升级
- macOS 14 及以上、Apple Silicon。v1.1.7 用户请退出 Claudaddy，下载 GitHub Releases 上的 v1.1.8 DMG，将 Claudaddy 拖入「应用程序」替换旧版。覆盖安装 App 会保留已有工作区。
- 已有虚拟机若要启用新的 Guest 服务，请先确认备份，再在 VM 的 root shell 中通过设置里的「安装 Claude、Chromium 与 MCP」刷新工具并重启 VM。想让以后新建的 VM 使用随包更新的 Debian 镜像，可在设置中点「离线释放 / 修复」。这一步会更新底座，不会刷新已有 VM 的虚拟磁盘。

## [v1.1.7] - 2026-12-07

### Highlights
- **二级窗口 IP 胶囊国家一致性校验与直连实时同步**：在出口 IP 胶囊右侧自动比对实际出口国家与虚拟机设定指纹地区，国家一致时显示绿色 `✓`（与 VM 状态勾一致），不一致或尚未校验时显示醒目 `!` 提示；切换代理/本机直连、测速或切回窗口时自动同步校验并支持点击重检。
- **住宅 ISP 与服务器/机房 IP 颜色区分**：出口探测自动识别运营商与机房/代理属性；主界面虚拟机卡片上仅住宅/ISP IP 显示绿色 `IP ✓`，服务器/机房 IP 显示琥珀黄色 `IP ✓`（文字相同、颜色区分），并在网络设置中展示 IP 类型与运营商名称。
- **订阅节点持久保存 + 穿透宿主机 TUN 隔离直出**：一次拉取成功后节点列表持久保存在宿主机本地（`0600` 权限，不进 VM），订阅链接存入钥匙串；重启与切换任意虚拟机节点列表一直在，更新失败时保留旧列表。修复 `reqwest` 缺少 `gzip`/`brotli`/`deflate`/`socks` 导致的机场压缩响应与 SOCKS5 代理失败，新增 `anytls://`/`tuic://`/sing-box JSON 解析与 4 层递进本地代理探测；内置 `sing-box` 启用 `auto_detect_interface` + Fake-IP DNS 兜底，宿主机开启 Clash Verge TUN 全局模式时各虚拟机节点仍独立直出互不冲突。
- **网络设置即时展示当前已选节点 / IP & 翻译 API 一键复用**：选中订阅节点后立即在代理卡片顶部与节点列表上方显示专属「当前已选」行并在列表内高亮当前项，后台静默测速更新出口 IP 与 ISP 属性；未配置翻译 Key 的虚拟机顶部显示一键复用已有翻译 API 横幅（各虚拟机缓存仍独立隔离）。
- **二级窗口话题模型/推理等级记忆 & 运行态单点顺时针动画**：为每个话题独立持久化已选模型、投入程度与权限模式，缩小/关闭重进或切换话题不再重置为默认；运行中状态指示改为等大小四点单深蓝顺时针转动。
- **自动更新（Ed25519 签名清单 + 增量）与零遥测本地崩溃诊断导出**：新增 macOS 原生顶部菜单项 `Check for Updates…` 以及「更新与诊断」设置页；支持 Ed25519 签名清单校验与复用本地 546MB 离线镜像的增量更新；自动捕获 Rust Panic 与前端异常写入本地日志，支持一键导出自动脱敏（剥离全部 Key/密码/Token）的 `.tar.gz` 诊断包。
- **主/副窗口原生拖拽修复、手动启停与休眠自愈**：补齐 Tauri v2 窗口拖拽 ACL 权限，修复主窗口与二级窗口顶栏无法拖动问题；取消打开应用自动启动全部虚拟机，改为全部手动按需启动，并完善 `⌘Q` 退出时 VM 与 `sing-box` 清理；新增 `scripts/smoke_vm_network.sh` 一键回归脚本，并为 `claudaddy-vz-helper` 接入 `IOKit` 休眠唤醒监听自动恢复挂起 VM。

## [v1.1.6] - 2026-12-06

### Highlights
- **翻译 Token 消耗与缓存命中时长实时监控**：翻译引擎自动采集真实 API 返回的 `prompt_tokens` / `completion_tokens` / `total_tokens`、平均耗时与缓存节省估算 Token，并在每台虚拟机独立的 SQLite 缓存中持久化累计消耗、最早缓存时间与最近命中时间；二级窗口右下角工作区运行状态弹层新增「翻译 Token 消耗」与「翻译缓存与命中」两行完整详情。
- **运行中会话四蓝点交叉动画升级**：强化侧边栏运行中会话的 4 点对角交叉位移与呼吸高亮效果；会话运行中由四蓝点占据行尾最右侧，停止后再自动恢复 `...` 操作按钮（运行中仍支持右键菜单）。
- **历史会话文件修改 Diff 完整呈现**：Guest Agent 加载历史会话时同步保留 `Edit` / `MultiEdit` / `Write` 的改动内容，重开历史会话点击 `>` 即可与实时会话一样查看红绿代码 diff。
- **二级窗口浅色沉浸顶栏与棕红双胶囊**：移除深色原生标题栏，改为 macOS `overlay` 浅色一体顶栏，红绿灯右侧依次展示实心棕红虚拟机胶囊（如 `#2 jp02 · Claude Code`）与白底棕红框/棕红字出口 IP 胶囊（点击可复制 IP）。
- **机场 HTTPS 订阅与节点解析对齐 Clash Verge**：支持任意直连异常/空结果自动回退系统代理、多 User-Agent 兜底（`clash-verge` / `clash.meta` / `ClashforWindows`）、自动拉取 `proxy-providers` 远程列表；增强 Clash YAML 容错（BOM、锚点合并、重复键无关区块隔离、纯数字密码/`short-id` 兼容），并新增支持 `anytls`、`tuic`、`hy2`、`ports` 与 `alpn`。
- **主界面侧边栏精简**：移除主窗口侧边栏多余的「安装 / 更新 Claude」按钮。

## [v1.1.5] - 2026-12-06

### Highlights
- **独立 Claude Code 桌面窗口深度对齐官方 UI 与交互**：左侧浅灰导航栏（`#F7F7F6`）与右侧纯白画布（`#FFFFFF`）、`⌘K` 居中搜索弹窗、项目折叠分组与右键/浮层操作菜单，支持单个工作区项目移除与单条历史会话删除（联动 Guest Agent `POST /v1/sessions/delete`）。
- **实时模型列表刷新与推理投入程度子菜单**：接入虚拟机 `GET /v1/models` 实时拉取可用模型，支持「更多模型」、一键刷新模型列表以及合并式「投入程度（自动/低/中/高/超高/最高）」飞出子菜单，并修复 `--effort` 参数透传。
- **账户 5 小时与 7 天使用量双圆环指示器**：右下角在虚拟机运行状态圆环旁新增账户配额圆环，通过隔离代理实时查询 OAuth 账户 5 小时窗口与周使用量百分比及重置倒计时。
- **真实外挂程式（Plugins / MCP / Skills）管理页**：新增官方风格「外挂程式」视图，对接虚拟机内真实 MCP 服务器启停/新增/删除、Claude Code 插件 CLI 安装管理与常用 MCP 推荐目录。
- **翻译发送整段展示与动态目标语种标识**：开启双语发送时在用户消息卡片内完整展示实际发给 Claude 的译文及一键复制，并按当前配置的上行语种动态显示语言标签（如「已译为日文发送」「已译为英文发送」）。

### Fixes & Improvements
- 修复独立工作区窗口（`workspace-*`）被 Tauri ACL 拦截 `plugin:dialog|open` 导致无法添加本地文件夹与选择附件的问题。
- 修复 DeepSeek 模型名大小写敏感（如 `Deepseek-flash` 触发 HTTP 400），自动规范化为小写发送。
- 修复侧边栏会话/项目更多菜单在滚动容器内被裁切的问题，改为 `fixed` 定位悬浮渲染。
- 支持附件剪贴板 `⌘V` 粘贴截图、拖拽上传与多文件暂存至虚拟机工作目录。

## [v1.1.4] - 2026-12-06

### Highlights
- **独立 Claude Code 桌面窗口**：从主界面启动后直接弹出独立的官方风格工作区窗口，左侧项目/历史会话/搜索/账号，右侧工具摘要、任务卡、实时耗时、输入栏、模型与权限选择；窗口使用浅色标题栏与天蓝近白主题。
- **输入先翻译再发送**：二级窗口的输入会先按当前虚拟机配置的「发给 Claude 的语言」翻译，再把译文发给 Claude Code CLI，界面气泡保留原文；支持 25MB 以内的图片/文件附件，复制进项目目录后交给 Claude 读取。
- **推理档位与模型**：二级窗口新增自动/低/中/高/超高/最大推理档位，透传到 `claude --effort`；模型支持默认/Opus/Sonnet/Haiku，权限支持确认/自动/仅规划。
- **36 种上行语言下拉**：翻译设置改为两级下拉，前 10 个常用语言，第 11 项「更多语言」展开其余 26 种，共 36 种。
- **浏览器翻译扩展自动安装**：虚拟机内自动配置 Google Translate 与沉浸式翻译扩展及企业策略，并在已安装时避免重启 Chromium 踢掉活动 CDP 连接；修复扩展设置页导致的 CDP 403。
- **主窗口/二级窗口职责拆分**：主窗口只保留虚拟机卡片与启动/网络/设置入口；会话、账号、输入框集中在独立的 Claude Code 桌面窗口，避免两处重复。

### Fixes & Improvements
- OAuth 登录复用已打开的 claude.ai 标签，避免重复窗口。
- 主界面启动按钮在启动 VM 后自动打开独立工作区；VM 卡片启动同样弹出对应虚拟机窗口。
- 会话列表显示时间与真实宿主项目名，同名历史会话可区分。
- 独立窗口连接状态、登录状态和会话历史自动轮询刷新。

## [v1.1.3] - 2026-12-04

### Highlights
- 隔离浏览器支持独立全屏和还原。每台虚拟机的终端均可弹出、缩放和收回，保留运行中的命令并同步访客终端行列数。
- **彻底修复双虚拟机/多虚拟机开机一直转圈的问题**：
  - 根因定位：`claudaddy-guest.service` 与 `systemd-remount-fs.service` 并发启动形成竞态，导致内核 `ro` 根分区未完成重新挂载前写入 `/etc/machine-id` 报 `Read-only file system` 退出，Chromium 与 Agent 守护进程未拉起。
  - 修复方案：内核直启挂载 `root=/dev/vda1 rw` 彻底消除竞态，叠加宿主机轻量开机自愈看门狗、Guest Agent 状态请求并发去重、`smoltcp` 半开连接及时回收与多虚拟机错峰启动。
- **多协议代理节点直贴 + 订阅 / Clash YAML 导入挑节点**：
  - 内置官方 Apple Silicon `sing-box` v1.14.7 侧车，支持 `vless://`、`vmess://`、`trojan://`、`ss://`、`hysteria2://` / `hy2://` 单条直贴，以及订阅 URL / Clash YAML / Base64 订阅导入搜索挑节点，每台虚拟机独立并行热切换并完整沿用 Kill Switch 与零泄漏网关。
- **每台虚拟机实时 CPU 与内存占用数值**：
  - 通过虚拟机内部 `/proc/stat` 与 `/proc/meminfo` 零开销实时采集，在左侧「多虚拟机」每张卡片与「设置 → 隔离虚拟机」面板中实时展示每台虚拟机的 CPU 占用百分比与实际内存用量 / 上限。
- **美国东西海岸等多时区细分与翻译 Key 自动复用**：
  - 在「设备指纹与地区」和「新建独立隔离虚拟机」加入按地区分组的默认时区下拉选择器（细化美东、美中、美山、亚利桑那、美西、阿拉斯加、夏威夷及亚太/欧洲/加拿大常用城市）。
  - 新建虚拟机时默认自动复用已保存的翻译 API Key，同时支持从历史记录下拉切换或填入新 Key，并在翻译设置中提供一键填入历史 Key 与同步到其他虚拟机功能。
- **Chrome 风格内置隔离浏览器 + 全虚拟机共享单份官方 Claude Code**：
  - 升级内置隔离浏览器为 Chrome 多标签页与地址栏体验，支持全屏自适配、右键菜单、书签栏与 macOS 快捷键；全部虚拟机共享宿主机唯一一份官方 `@anthropic-ai/claude-code`，各虚拟机账号登录态与配置 100% 隔离。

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
