# Kettu 调研 · 2026-12-28

本文是固定历史快照。Kettu 代码路径和行号均以 v0.1.112 / b72a0ba6428f646149afeeb6341175d8a4e7a7e1 为准；2026-12-29 的本机交互观察对象是已安装的 Kettu，且构建号未独立核对。这些内容不是 Aster 当前 UI 或验收证据。Aster 当前状态以 FEATURE_MATRIX.md、ROADMAP.md、ACCEPTANCE.md 和源码为准。

本机 Git 检出 b72a0ba6428f646149afeeb6341175d8a4e7a7e1（提交日 12-27）与 GitHub API 缓存 v0.1.112 的标签一致，发布于 12-28 02:33:27 UTC。package.json 的 0.0.0 是占位。发布说明涵盖 Inbox、远程桌面、主机提及、Kimi 目标、切换性能。初次 DNS 失败，后续用 GitHub releases/latest 在线核对了标签、日期和目标 SHA。[源码](https://github.com/KettuAI/Kettu/tree/b72a0ba6428f646149afeeb6341175d8a4e7a7e1) · [版本](https://github.com/KettuAI/Kettu/releases/tag/v0.1.112)

## 代码和运行路径

统计 src 中 ts/tsx，括号为文件名含 .test. 的数量。renderer 3276 (221)，preload 13 (2)，main 532 (208)，agent-host 2316 (840)，remote-host 123 (60)，terminal-host 38 (15)，device-host 34 (11)，plugin-host 9 (1)，daemon 101 (44)，shared 1251 (479)。已做全树索引及主链路抽查，未逐行审阅或执行上游测试。

- electron.vite.config.ts 和 vite.{daemon,web,viewers}.config.mts 拆分目标。main/agent-host.ts、daemon/forked-host.ts 接入宿主，shared/agent-host.ts 定义参数、结果和事件。agent-host/rpc.ts 按 portId 和设备上下文校验、限流、分发和降级 diff。断开释放观察关系。shared/remote/allow-list.ts 限制设备方法。
- agent-host/catalog.ts → agent-manager/slot.ts → driver.ts。单进程 stdio 和 hosted 驱动生命周期不同。agents、providers、账户、环境和启动选项分别维护。acp/connection.ts 处理流式 session/update、工具、审批及厂商差异，另有 codex、claude、pi 专用路径。agent-process.test.ts 对 EBUSY/ETXTBSY 有界重试，与 ENOENT 区分。
- sessions.ts 持有活动会话，shared/thread.ts 表达消息，session.patches 推增量，sessions.list(since) 按 revision 返回 changed/removed 或 full。session-dispatcher.test.ts 覆盖过期摘要、发送失败释放订阅和远端权限传递。storage.ts 对带版本 JSON 做迁移、合并写入和原子替换，search/index.ts 独立维护 SQLite 索引。
- terminal-host/terminals.ts 管理 node-pty，flow.ts 处理流控，replay.ts 保留有界 UTF-8 尾部。agent-host/workflow/engine.ts 沿图边推进，核对角色和交付项。routines/scheduler.ts 按墙钟重算定时器，考虑配额暂停。
- remote-host/relay-switch.ts 按开关建立出站连接。remote-host/pairing.ts 仅允许一次在途配对，五分钟有效、五次失败失效，确认绑定 attempt。shared/remote/noise.ts 以 Noise IKpsk1 配对，IK 重连。protocol.ts 握手后协商能力，按 received 恢复。生产 Relay 服务端实现待另核。
- docs/plugins.md、packages/plugin-api 和 agent-host/plugin-runtime 区分声明式扩展、QuickJS WASM 权限沙箱、显式本机程序。安装校验路径、符号链接、大小、数量和大小写冲突。docs/themes.md 的 DOM 选择器需转换为 CPUI 主题语义。

## 回归线索

缓存有 159 个 Release、13422 个 issues API 条目（含 PR）、最近 100 条 PR。大 PR 文件尾部截断，仅解析出前 3782 条完整记录。抽样报告未复现。长文件名附件、跨 Markdown 样式查找、远端子会话权限继承应分别测试。[#13502](https://github.com/KettuAI/Kettu/issues/13502) · [#13499](https://github.com/KettuAI/Kettu/issues/13499) · [#13479](https://github.com/KettuAI/Kettu/issues/13479)

会话切换及隐藏 DOM 回收、Kimi 目标和版本提升有 PR 记录。ROADMAP.md 把 NAT 穿透、Android 原生端列为后续，Issue 标题不足以确认交付。HarmonyOS 来源为 Aster 任务书。[#13126](https://github.com/KettuAI/Kettu/pull/13126) · [#13134](https://github.com/KettuAI/Kettu/pull/13134) · [#13197](https://github.com/KettuAI/Kettu/pull/13197) · [路线图](https://github.com/KettuAI/Kettu/blob/v0.1.112/ROADMAP.md)

## 许可

LICENSE 和 package.json 为 AGPL-3.0-only。LICENSE-EXCEPTION 仅授权特定 affectUI 组合，相关文件受单独限制。插件 API 声明按指南另用 MIT。Aster 独立实现，矩阵仅索引公开接口名和位置。若引入 AGPL 覆盖代码，分发时需保留许可及版权、按相应条款提供对应源码，修改版经网络提供交互时还须评估第 13 条源码获取入口。品牌、图标和 affectUI 资产排除在复用范围外。

## 注册表到处理器的追踪

递归展开 shared/agent-host.ts 的 HOST_METHODS（848），shared/terminal-host.ts 的 TERMINAL_METHODS（14）和 shared/remote-desktop.ts 的 REMOTE_DESKTOP_METHODS（15）。共 877 个唯一键。FEATURE_MATRIX.md 记录每个注册点、类型声明、分发键，另定位 862 个校验点和 641 个含对应字面量的测试。回读 4134 个文件行号，均能匹配对应方法名。这项核对覆盖静态入口；每个判断分支、测试断言、外部服务、隐藏交互仍需继续审阅。

- agent-host/host.ts:11529 的 sessions.create 对来自其他主机的选项施加权限上限。Aster 按设备角色与 Agent 工作区能力取交集，已有项目目录和 Agent 绑定，仍无项目级 ACL。
- agent-host/git/handlers.ts:73 的 git.status 在有调用端口时保留目录观察，端口消失时仅查询一次。该调研时 Aster 按需读取；当前已实现 ObserveGit 条件轮询刷新，尚无服务端主动推送。
- agent-host/host.ts:12702 的 files.read 处理编码选择、设备媒体来源和打开文件追踪。Aster 桌面已支持 UTF-8 文本及 PNG/JPEG 预览，移动端工作区仍以文本预览和下载为主；Server 的 read 仍是文本接口，编码选择、媒体来源和打开文件追踪未实现。
- terminal-host/start.ts:131 和 main/remote-desktop/host-service.ts:1276 是独立分发面。终端的输入、确认、重连、接管以及远程桌面的画质、关键帧和控制切换需要分别验证。

## 补充追踪

- agent-host/marketplace/mcp-tools.ts 通过引用传递环境和请求头，按权限模式决定是否请求用户确认。routines/scheduler.ts 限制单次计时等待在 60 秒以内。Aster 先支持受信配置、调用审批、固定间隔和去重。
- agent-host/workflow/engine.ts、workflow/graph.ts 和 shared/artifacts.ts 是工作流推进和交付物的对照入口。Aster 独立实现无环图，版本化保存产物。
- main/update-provider.ts 与 main/updater.ts 对更新清单验签，update-range-resume.ts 处理断点与摘要。Aster 独立采用带签名的稳定版 JSON 清单和同目录临时文件。

- remote-host/ssh.ts 的通道使用系统 ssh -W 访问回环端口，远程安装脚本是独立路径。ssh-idle.ts 按活跃工作判断是否可进入待机。Aster 的 SSH 连接面向已部署的 Server。UI 与 API 共享 HostRuntime，事件长轮询在非订阅操作期间保留。

## 本机交互核对 · 2026-12-29

用独立配置、隔离网络和 X11 显示启动已安装的 Kettu。核对首次使用、主机选择、空会话、附件、外观、记忆、自动化、市场、用量和产物。该安装包的构建号未独立核对，源码定位仍采用上文的 SHA。没有查看用户真实会话，没有把参考应用截图和图标放入分发包。

- 空白工作区保留输入区域，附件从输入区进入，主机与项目选择跟随当前上下文。设置把本机偏好和主机侧功能分开。记忆支持按层查看与搜索。
- `agent-host/attachments.ts` 用内容哈希、附件记录与临时路径授权区分待发送和已发送文件。Aster 使用本地显式选择、发送时传字节的方式，Server 不解析客户端路径。
- `agent-host/memory/layer-turns.ts` 串行化同层修改，`memory/secrets.ts` 检查常见凭据形态。Aster 采用 SQLite 条件版本写入，记忆需要用户逐条选择，项目跟随 Server 上规范化的工作目录。Bot 独立记忆、第三方检索后端另列。
- 市场入口分本地和需要联网的来源。自动化与产物提供按类型的创建入口，空白态仍允许从模板开始。视图设计优先反映当前主机真实可用能力。

在同一 Kettu 快照中复查 agent-host/marketplace/mcp-check.ts 的本地与远程探测、agent-host/mcp-router/router.ts 的连接分发。原实现可选择 SSE 或 Streamable HTTP。Aster 当前已实现请求级 Streamable HTTP 与 2025-11-25/2026-07-28 版本选择；传统独立 SSE 地址尚未接入，L24 仍是路线图追踪项。

## Agent 运行控制

在同一份 Kettu 源码中追踪 `src/agent-host/agents.ts` 的 ensureReady（1370–1460）和 stop（5153–5198），以及 `src/agent-host/agent-manager/` 的账户、配置监听和后台会话逻辑。`src/shared/settings-catalog.ts` 还区分启用项和启动方式。进程生命周期和用户可见的启用状态需要分开处理。

Aster 每个执行轮次按需启动子进程。启用和恢复改变队列准入，空闲时进程数可以为零。停止只对确认的在途任务生效，重启清除对应的外部会话续接记录。远端可执行程序仍由主机配置。账户登录、供应商管理、配置热更新和安装更新在 A01 分开追踪。

### 运行期间的补充消息

[ACP v1 扩展规范](https://agentclientprotocol.com/protocol/v1/extensibility)定义扩展字段和自定义方法的机制，具体能力需要双方协商。在 Kettu 的 `src/agent-host/acp/connection.ts` 第 3263 行和 6009–6066 行、`acp/omp-access.test.ts` 第 155 和 228 行核对了 `_meta.steering.supported`、`_session/steering` 及两个确定性结果。Aster 单独实现这个协议分支，未宣称所有 ACP 对端都支持它。Kettu 还有按版本处理的 agy 和 Pi 适配路径，需要独立的兼容性验证。

### ACP 文本文件

Kettu 参考快照的 `src/agent-host/acp/connection.ts` 第 625 行未声明读写能力。[ACP v1 文件接口](https://agentclientprotocol.com/protocol/v1/file-system)规定在能力协商后可调用读写，写入不存在的文件时应创建。Aster 针对任务书的审批要求自行实现，协商时按主机配置收敛权限，文件夹需要已经存在。

### 供应商入口

参考源码 `src/agent-host/agents/codex.ts` 第 30–36 行采用 Codex app-server。`src/agent-host/agents/claude-code.ts` 使用 Claude Agent SDK，并在 `src/agent-host/claude/connection.ts` 第 2586 行附近分离主会话与子调用增量。Aster 的两个 CLI 配置分别基于 [Codex 非交互接口](https://developers.openai.com/codex/noninteractive/) 和 [Claude 命令行接口](https://code.claude.com/docs/en/cli-reference)。原生双向协议、SDK 生命周期和 CLI 的功能范围分别跟踪。

### Codex 双向服务

对照 [App Server 官方接口](https://developers.openai.com/codex/app-server/)、本机 Codex CLI 0.180.0 的 `app-server generate-json-schema` 和 Kettu 的 `src/agent-host/codex/connection.ts`、`approvals.ts`。分别研究初始化、线程与回合标识、客户端请求、流式通知和授权。USB 设备、桌面登录与这一协议没有运行依赖。Aster 独立实现 stdio 传输和审批，未导入生成文件或参考项目代码。

### 结构化交互

基准提交的 `src/agent-host/acp/connection.ts`（631、660–662）、`src/agent-host/elicitation.ts` 和 `src/agent-host/codex/approvals.ts`（312、370）分别处理用户提问与供应商回包。已对照 [ACP 表单范围](https://agentclientprotocol.com/protocol/v1/elicitation) 以及本机 Codex CLI 0.180.0 导出的 ToolRequestUserInputParams / Response。Aster 为当前会话生成独立问题 ID，使用一套表单客户端，区分用户回答、命令审批和工作流节点。

### 计划与工具更新

在上述检出中，`src/agent-host/acp/mapper.ts` 598–727、1238–1242 用工具标识合并部分更新，遇到同回合的新计划时更换条目。Codex 适配见 `src/agent-host/codex/mapper.ts` 的 `turn/plan/updated` 和 `item/completed` 分支。Aster 把展示信息和审批分离，由 Server 为每个回合合并。工具原文、输出、参数及内部推理默认进入按会话权限可见的时间线（方案 B，详见 SECURITY.md）。

## 本机 Kettu 0.2.1 对照 · 2026-12-31

已安装 `/root/Applications/Kettu-x86_64.AppImage` 的 `app.asar/package.json` 和 `app-state.json` 均确认当前版本为 0.2.1。0.2.0/0.2.1 功能来自本机 `release-notes-cache.json`、安装包语言资源及隔离运行观察；源码行号仍属于上文 0.1.112，不能混作当前版本源码证据。

本次在独立 Xvfb、临时 HOME/XDG 目录中运行安装包，依次核对欢迎页、本地模式选择、Agent 发现和空白主工作台；未读取真实会话、未登录账户、未修改用户配置，也未把参考截图或品牌资产复制进 Aster。当前主工作台以新建会话、总览、产物、定时任务、市场和用量为一级入口，Bot 与项目分组位于侧栏，Composer 同时提供项目、模型和对话/工作流选择。Aster 已有相近的工作台骨架，但保留独立收件箱、工作流和远程桌面等入口，不以隐藏已有能力来追求像素一致。

0.2.x 新增或重点调整的对照项如下：

- 总览跨项目和电脑汇集运行、等待与未读工作，可直接回答、停止、归档和批量处理；提供实时工作流图与“离开期间”摘要。S112 已在当前主机实现快照确认停止/归档；当前主机总览「待处理」已复用收件箱的 Agent 与工作流回答和审批，S119 已实现当前组合筛选下的批量空闲归档，跨主机聚合、批量停止和实时图仍待补齐。
- 收件箱采用两栏布局，支持直接回答、稍后处理与撤销。S113 已实现两栏、真实 Waiting 分组、Agent/工作流直接回答、按权限审批及逐项阅读状态撤销；S114 已实现按设备持久化 Later、改期/取消、独立撤销和到期恢复。撤回领域操作仍未实现，撤销文案明确只恢复阅读状态。
- 侧聊支持 `/side`、多浮窗、停靠标签及 Agent/模型切换。S112 已支持 `/side`/`/btw`、独立侧聊及已有侧聊模型/推理强度选择；S117 增加空闲侧聊 Agent 切换、prompt-cache 说明与一键切回（参考 0.2.1 Release Notes 记录，不验证 Kettu 内部实现）；多浮窗、拖拽仍未实现。
- Composer 增加提示词暂存箱菜单与撤销；`@` 可指派已配对电脑。S112 的暂存箱已完整保存文本、附件、记忆与模型选择，支持交换和清空撤销；跨电脑 `@` 指派尚未实现。
- 0.2.1 合并电脑选择与远程访问入口，并加入本地性能录制。Aster 保留自己的主机、设备和远程桌面分组，后续按实际工作流评估，而不是只复制按钮位置。

上述 Release Notes 只证明参考功能入口与预期行为，不是 Aster 验收证据。完整实现仍须分别核对协议、权限、失败恢复和真实窗口测试。

## Kettu 0.2.1 真实操作复核 · 本轮

本轮从已安装 AppImage 提取 Kettu 0.2.1，在独立 Xvfb、临时 HOME/XDG/user-data 中运行，使用真实 X11 鼠标键盘依次操作欢迎页、本地模式、Agent 发现、工作台、模型、项目、总览、收件箱和设置。网络代理指向不可用的回环端口，未登录账户、未发送 Agent 任务、未读取真实会话；代理失败提示属于测试环境。参考截图只保留在临时目录，没有复制进 Aster。

REA Computer Use 的 AppImage 请求路由缺少 `REA_BUILD_COMPUTER_REA_ARCHIVE`，本机也没有可复用的导出 AgentEnv；`capture_electron_scenario` 另因目标关闭 `EnableNodeCliInspectArguments` 而不能附加。因此本轮不是 REA 容器证据，而是隔离 X11 的真实操作证据。文件打开的桌面对话框因隔离环境缺少桌面 portal 未显示，未据此推断 Kettu 的正常文件选择行为。

实测的人机交互结论：

- 本地模式沿用本机 Agent 与登录，空白工作台将项目、主机、模型和对话/工作流选择集中在 Composer；项目弹层提供搜索、“无项目”和 Ctrl+O 打开项目。模型弹层按供应商分栏，读取失败提供明确重试。
- 总览与收件箱在同一位置切换；空态说明分别指向当前工作和需要处理的消息。设置提供搜索、通用/外观/布局/对话/通知/快捷键等分类，以及本机与主机侧对象分组；快捷键页可搜索和编辑。
- 新会话输入后，侧栏立即显示“草稿”，从总览返回不会强迫先填写新建对话框。`Alt+Shift+S` 将当前输入收入暂存箱、清空 Composer、移除草稿标记并显示暂存数量；恢复后标记和内容一起回来。Aster 原先只有完整暂存菜单，缺少这条连续反馈，S120 已按同一状态机补齐，不复制 Kettu 代码或品牌资产。

这些结论仅覆盖上述隔离操作。真实供应商模型、跨主机待办、Kettu 内部协议和正常桌面 portal 仍需各自独立验证。

同一 Kettu 快捷键页还展示 Ctrl+O 打开项目、Ctrl+Shift+N 新建无项目会话、Ctrl+Shift+[ / ] 上下会话，以及可搜索/编辑的快捷键设置；首页把问候和 Composer 作为集中任务入口。S121 在 Aster 中实现对应键盘流、设置搜索和宽屏居中任务组。上述按键名称与设置结构来自真实页面观察，具体平台冲突和可编辑绑定仍属 Aster 自有实现与后续验收范围。

## Kettu 0.2.1 完整源码与 Computer Use 联合取证 · 2027-01-01 凌晨

本轮修正了参考基线：此前缓存 `/root/.cache/aster-ref/kettu` 是 `v0.1.112`（提交 `3a31dcd`），且 git sparse-checkout 只包含 `agent-host/main/shared`，不含 `renderer`；本机运行的 AppImage 是 **0.2.1**（同时存在已下载未重启的 0.2.3 更新提示）。本轮从上游克隆精确标签 `v0.2.1`（提交 `2edaff527c59bb3c76ccf9e5243e60f9c41453ce`）到 `/tmp/kettu-v0.2.1`，包含完整 `src/renderer`、`src/shared/theme-components/kettu`、`packages` 与 `tools/fake-agent`。Aster 的实现仍是独立编写的 Rust CPUI 代码，不复制 Kettu 品牌资产或前端代码；借鉴的是信息架构、人机交互流与视觉几何/token 规律。

### 两条 Computer Use 实证通道

1. **本机运行中的 Kettu（Wayland）**：使用 AppImage 自带 `cua-driver 0.79.3` 独立 socket 连接。Wayland 下因合成器不提供经认证的窗口几何，`get_window_state` 拒绝伪造窗口截图（`surface_identity_unproven`），但 AT-SPI 控件树可读。Kettu 实时用量计时器会导致跨进程 CLI `call` 的 `element_token` 立即过期（`stale_element_token`），改用 `run_script` 在驱动内部按 `role+name` 即时定位动作，完成 63 次调用的只读走查（首页、模型菜单、+ 菜单、总览、收件箱、产物、定时任务、市场、用量、设置各分类），最后关闭弹窗并恢复原「市场」页，未触碰重启更新、停止任务或任何开关。
2. **隔离 Kettu 0.2.1 + 官方 fake-agent（Xvfb :777）**：设置打包版同样支持的环境变量 `KETTU_FAKE_AGENT` 指向官方 `tools/fake-agent/main.ts`（Kettu 用 Electron 内置 Node 运行，依赖装在隔离目录），独立 HOME/XDG/D-Bus/AT-SPI/user-data-dir、回环无效代理防止外联，并编译了一个极简 X11 WM 支持 `_NET_ACTIVE_WINDOW` 激活。全程用 `cua-driver`（截图、点击、输入、按键、`run_steps`）完成 onboarding 并触发 `/basic-turn`、`/approvals single`、`@clo` 等真实场景，产出 25 张 1280×820 截图（在实验机 `/tmp/kettu-lab/screens/`，不入库复制 Kettu 图，仅作对照证据）。原生文件对话框在 bare Xvfb 无 portal 环境下不弹出，项目通过种子文件登记。

### 实测与源码核对后的关键结构差异

- **外壳与色板**（`styles/tokens.css`、`theme.css`）：侧栏/桌面浅 `#f8f8f8` 深 `#0e0e10`，主画布 `bg-app` 浅 `#ffffff` 深 `#141416`，浮起面 `#212124`；主文字 `#383838`/`#d0d0d0`；细线 `rgba(0,0,0,6%)` / `rgba(255,255,255,8%)`；控制蓝 `#0060e2`/`#5b9aff`；浅蓝主按钮是 **9%/16% 浅蓝 tint + 蓝字**（非实心蓝块）；等待提示是橙色点（`#fa5615`）。基准圆角 6、侧栏行圆角 8、卡片 12、Composer 16，侧栏行高 30、顶栏高 44。
- **桌面 Canvas 结构**：侧栏宽 272px 浮在桌面上，主区白/深画布从 44px 顶栏下方开始，右/下留 8px 桌面边距、圆角 12、1px 细边。Aster 原先非会话页用灰底 `t.background`、顶栏右侧堆 10+ 图标，导致工具栏噪声大。
- **新建会话主路径**：点击「新建会话」**立即进入空白 Composer**（侧栏顶行或右侧出现「草稿」反馈），不弹强制填标题/项目的模态框。Aster 在 S121 仍默认弹「项目/Agent/标题」对话框（只有点「直接开始」才进草稿），本轮把主路径改成直达草稿，保留「指定标题新建」为次要菜单项。
- **首页几何与问候**：Kettu 新会话不是垂直居中整组，而是顶部留白 `max(56px, 22vh-8px)`、标题 28/34/500（默认「你好，我是 Kettu」，也见轮换问候「慢慢来」），列宽 `min(672px, 100%-48px)`；下方可有「接着上次继续」最近会话列表（最多 2 行）。
- **Composer 双层托盘**：单张白卡（深 `#1c1c1e`）+ 底部独立灰托盘（浅 `#f5f5f5`、深 `#161618`，高 36px，无内层第二圈边框）。工具行是 `+`（弹出文件/产物/浏览器截图/@提及/命令菜单）、权限胶囊（`Ask`/`完全访问` 等），右侧暂存图标、模型+强度合并胶囊、**28×28 正圆发送键**（浅蓝 tint 圆钮蓝上箭头；运行中空草稿时为**墨色圆底白色停止方块**）。灰托盘左侧主机 + 项目（项目弹层向下弹出：搜索、`无项目`、项目列表、`打开项目… Ctrl+O`）+ 工作位置，右侧首页为 `对话 | 工作流` 分段，会话内为分支与配额/上下文仪表。模型弹层宽 ~420px：左侧 48px 智能体/角色图标竖栏，右侧模型列表 + 思考强度 + 开关 + 键帽页脚。
- **对话与审批**：用户消息是右侧紧凑圆角小气泡（不带「你」头像标题）；连续工具默认折叠成单行 30px 摘要（如「读取了 A、B 等文件 · 编辑了 C +4 −4」），点开才是步骤行；文件变更汇总卡列文件名和 `+/-` 数；审批卡右下按钮层级为红字「拒绝 Esc」、浅蓝「允许一次」、绿色文字「始终允许」（Aster 后端 `Decide` 只有 allow bool，不伪造「始终允许」）。运行中占位为「排队一条消息 · Esc 停止」。
- **右侧工具启动台**：右上打开右侧标签面板（约 448px），默认是 2×4 彩色插画卡片：终端、网页、侧聊、文件、Git、产物、请求（模型请求记录）、移动设备，顶部有已打开标签（带 ×）和 `+` 返回启动台。Aster 对应映射到真实已有的终端、网页、侧聊、文件、Git、产物、任务（Aster 无模型请求日志，标签诚实叫「任务」）、手机投屏。
- **总览/收件箱合一与设置**：侧栏只有「总览」（无独立收件箱项，收件箱入口也收在顶部分段），顶部 `总览 | 收件箱` 胶囊切换；总览按项目分组，40px 扁平行（状态图标 + 标题 + 真实 `preview` 摘要 + 相对时间 + 行尾动作），支持多选批量停止/归档。设置是居中大弹窗（实测约 1060px 宽，左导航 236px、右内容列 576px、组卡圆角 12、行高约 60 左文右控件），快捷键页两列键帽按钮点击录制、Esc 取消、冲突提示、单项/全部重置。

本轮据此拆分为并行独立 worktree 切片实施，并由主线统一合并、接入快捷键与工作流启动、做真实窗口 CUA 回归。所有「完成」结论以最终 Rust 测试、Clippy 与 Linux X11/CUA 场景实测为准，见后续 `TESTING.md` 与 `ACCEPTANCE.md` 记录。
