# 跨端验收记录

> **S130 当前检查点（五大缺口补齐，2027-01-02）**：用户指定的 5 大类缺口已全部实现并经多层验证：定时任务五模式（一次/每隔/每天/每周/Cron）本地时区/DST 调度、未来三次预览、Bot 绑定与单次耗时、tick SAVEPOINT 故障隔离；MCP 自定义 HTTP Header 与 stdio env（0600 私有文件存值不入 DB）、OAuth 2.1（PKCE S256 + 动态注册 + 回环/粘贴回调 + 自动刷新单飞）、默认关闭自配 URL 的公共远端技能目录（digest 校验安装与离线黄条）；本机 Claude/Codex/Pi CLI 历史只读导入（原生续接条件绑定或副本续聊）；OpenAI Chat 单次 HTTP 请求审计明细与轮级汇总右侧 `请求` 面板（第 10 启动卡）；Kettu 式 `需求`（Feature）工作台（4 页签与真实审批/带输入 Rerun）、工作流可选版本审批门禁与 YAML 双向编辑、节点模型/强度绑定与 host 亲和约束、Ctrl+F 出现级内联高亮计数与 scope 实时计数；侧栏多选批量归档/停止、项目多根只读授权沙箱、项目级 MCP 网关白名单（fail-closed）与技能 UseSkill 白名单、工作树命名模板/复制文件/初始化命令与 `wait_init`；服务端 Bot 域全栈（记忆层、限额/超时、Webhook、SSH 探测、导出 zip 校验落盘后再删除）与 14 设置子页（默认保留原角色档案页坐标）。最终验证：`cargo test --workspace --locked` **1126 passed / 0 failed / 4 ignored**（35 目标），全工作区 `clippy --all-targets -D warnings` 零警告通过，`qa-desktop.py` **29/29** 通过，6 个独立 parity 脚本全过，同一隔离实例 9 组新功能真窗口 CUA **9/9 一次全绿**（证据见 `target/night/gap5-cua/gap5_cua_final_report.json` 与 `docs/screens/gap5-cua/`）。独立 reviewer 审查无 P0，8 个 P1 已全部修复并补回归测试。仍受平台/外部架构约束的边界（云账号/系统通知桥/官方托管市场 OAuth/跨机工作流 RPC 与 Bot 云迁移/非 OpenAI Chat 单次内部 API 不可见/非 Linux 桌面与移动真机）如实列于 [CUA_PARITY_REPORT.md](CUA_PARITY_REPORT.md) 第 5 节，不冒充全部平台无边界覆盖。

> **S129 历史检查点（Kettu 逐页 CUA 对照补齐，2027-01-01）**：已完成 Kettu 隔离实例 25/25 设置分类严格交互复测与全部主页面/隐藏详情页/Bot 14 设置子页/导入/归档/定时任务/市场实操（证据见 [CUA_PARITY_REPORT.md](CUA_PARITY_REPORT.md) 与 `docs/screens/kettu-cua/`），并将可落地的桌面能力补齐到 Aster：布局/对话/通知/浏览器设置归位、即时 `从这里重新编辑` 回填聚焦与 `放回原处`、多轮对话+文件联合恢复、工作流 Parallel/Repeat/Retry/AnswerStep 与保存即运行竞态修复、跨域与跨主机消息 scope 搜索（全宽结果布局修正）、收件箱全键盘与分屏焦点守卫、ACP/Codex/Pi 真实上下文窗口用量弹层、定时任务运行记录/复制/项目入口、右侧 Board Shelf 与第 9 启动卡、MCP UI 动态增删持久化热加载与自动工具发现、命令面板 Harness 深链与顶部居中不遮挡 toast。最终代码实测：`cargo test --workspace --locked` **956 passed / 0 failed / 4 ignored**（31 个目标），严格 `clippy -D warnings` 通过；`qa-desktop.py` **29/29** 串行通过；`workbench_parity` 13/13、`harness_parity` 5/5（本地 fixture 安装 Pi 7.8.9 与 8.0.0 更新取消回滚）、`keyboard_parity` 4/4、`project_parity` 7/7、`usage_parity` 与 `package_config` 均通过；Aster 新功能逐项通过独立 X11 真窗口 AT-SPI + OCR + 后端断言 CUA。仍未实现或受外部服务/平台边界限制的项（五模式/Cron 与 Bot 绑定、CLI 历史导入、LLM API 请求审计、需求 Feature 工作台、服务端 Bot 域、公共市场/OAuth、系统通知与通用 Computer Use、非 Linux 桌面与移动真机验收等）完整列在 `CUA_PARITY_REPORT.md` 第 5 节，不以假开关冒充完成。

> **S125 历史检查点**：跨域搜索、逐轮用量、Harness 本机安装闭环和表格交互已接入；Desktop 516 passed/1 ignored，工作台 13 组、逐轮用量和 Harness 独立 X11 场景通过，Kettu 逐页 CUA 证据经独立复核。项目设置核心、独立审查与 7 项真实 X11 已通过；旧场景最终组合回归 **30/30** 全部通过；跨待办键盘核心与真实 X11 已通过；Git 特殊配置/TOCTOU 已经独立 reviewer 确认 P0/P1/P2 全部关闭；真实 registry/OAuth、跨主机、动态 Orchestra、通用 Computer Use、其他 OS 与移动真机仍待验收。以[验证记录](TESTING.md)的当前检查点及最终报告为准，不把中间状态视为发布完成。

> **S124 历史状态（2027-01-01）**：Agent/Harness 页面已按 Kettu v0.2.1 拆分智能体实例与底层程序目录，补齐独立设置入口、紧凑实例行、Harness 双分组、页内详情与返回栈、未安装组内过滤、离线状态和深链。Desktop 470 passed / 0 failed / 1 ignored，Clippy 通过；`tests/desktop.py --harness` 真窗口全流程在 Debug 和 Release 均通过，截图与后端断言见 `target/screens` 和[验证记录](TESTING.md)。AppImage 内嵌主机启停复验通过，安装包位于 `dist/S124`。真实安装/更新执行、账户 OAuth 和其他平台验收不在本批范围。

> **S123 状态（2027-01-01）**：已完成 Kettu/Nimbeam 三方功能与 UI 对比及一轮交互、正确性收敛。全工作区测试通过（Desktop 463 passed/1 ignored、Server 101 passed/2 ignored、Storage 46、Runtime 32、Execution 11），Clippy `-D warnings` 通过；新工作台真窗口 12 组检查通过，真实 Chromium CDP 通过，旧文件、Git 推送和 Steer 场景复跑通过。设置模态、Composer 焦点、窄窗工具 Sheet、回到最新、键盘审批与辅助技术语义、Bot 立即运行均有实现和回归。Release 12 组检查、真实 Pi 回环与 AppImage 内嵌主机启停冒烟通过，Linux 安装包位于 `dist/S123`。旧终端自适应像素场景仍未通过；ACP 持久授权的跨入口真窗口与真实供应商规则、跨待办键盘流、通用 Computer Use、公共市场、动态 Orchestra/并行 lane 和全平台真机验收未完成，详见[三方对比](WORKBENCH_COMPARISON.md)与[验证记录](TESTING.md)。

> **S122 状态（2027-01-01）**：Kettu v0.2.1 工作台核心交互与 Agent 工具网关已在当前工作区完成后续功能补齐与回归修复。全工作区 `cargo test --workspace --locked`（Desktop 407、Server 100、Storage 46 等全部通过）与 `cargo clippy --workspace --all-targets -- -D warnings` 通过；真实 Pi RPC 与 Pi 网关 E2E 已有通过记录；`tests/workbench_parity.py` 真窗口 8 组检查在 debug 与 release 上均通过。旧 `tests/desktop.py` 像素坐标场景除 `--access` 外仍待按新界面重标定，不计为通过。明细与命令见 [验证记录](TESTING.md) 与 [变更记录](CHANGELOG.md)。


对应任务书第十四节。以下是截至 2026-12-31 的工程证据。通过仅限表中指定的路径。移动平台的网络、后台和证书状态需要在独立设备端复测。

|编号|验收场景|当前结果和证据|尚需核验|
|---|---|---|---|
|01|桌面连接本地 Server|显式外部 Server 模式由 Linux tests/desktop.py 的两个程序完成审批和产物；默认单可执行内嵌主机另在 Linux Xvfb 验证首次启动和退出离线（S108）|Windows 与 macOS 安装后的完整操作|
|02|桌面连接远端 Server|本机 OpenSSH 转发通过，人工断开通道后再审批|异地网络和代理环境|
|03|Android 连接|API 35 模拟器和 JVM 已通过独立配对凭据、HTTPS 会话、调度、审批与 PTY 测试|真机配对、TLS 和任务执行|
|04|iOS 连接|新版 SwiftUI 的模拟器已完成邀请、授权前后、应用重启、写入审批、工作流提问、收件箱、用量和补充（S101），iPhoneOS ARM64 归档通过|签名应用、证书导入与真机会话|
|05|HarmonyOS 连接|RemoteHost.ets 的请求验证通过，Node 替换 NetworkKit，核验过期问题拒绝和按版本评论。OpenHarmony SDK 已构建未签名 HAP|商业 SDK、签名、ArkUI 和真机 TLS|
|06|多设备访问同一服务|tests/relay.py 的证书操作员、查看者与审批者访问同一会话通过|实体设备同时使用|
|07|一个设备管理多台主机|桌面已保存主机名称、地址与最近位置，凭据和草稿仅在内存；移动端有多主机入口|不同认证方式间切换及持久化隔离|
|08|手机远程创建 Agent|会话可选已配置的 Agent，S73/S78 已覆盖停启、并发、重启等控制|手机注册/安装新 Agent、账户与供应商管理|
|09|手机发起 Coding 任务|服务端 Codex 实际只读回复、移动请求构造已分开验证|真机发起完整回合并检查用量|
|10|离线后 Agent 继续执行|tests/relay.py 关闭中继期间服务端命令完成|系统挂起真实手机后的完整回合|
|11|移动恢复后同步|Android API 35 从系统桌面返回后收到问题，回答结果和已读状态通过 Server 核对|三端系统回收进程后的恢复|
|12|手机审批|独立设备凭据通过中继恢复并审批文件，拒绝重复操作和无权访问|真机推送跳转后审批|
|13|手机查看 Diff|服务端暂存区差异与 Git 工作树有回归用例|真机长 Diff 的滚动与显示|
|14|手机操作终端|服务端 PTY 输入、调整和回放通过，HarmonyOS 协议用例通过|真机软键盘、控制序列和窗口自适应|
|15|网络切换|临时停止中继与 SSH 转发后恢复|Wi-Fi 与蜂窝切换、VPN 与弱网|
|16|Relay 故障|服务端任务和待审文件请求在故障期间保留|多 Relay 自动择路和故障转移|
|17|Server 重启|会话、排队任务和工作流审批恢复。运行中外部任务标记为中断|部署侧故障注入及持久卷丢失|
|18|撤销设备|令牌与证书撤销、既有 TLS 通道断开通过|硬件密钥与多端登出提示|
|19|非授权访问|无效令牌、过期邀请、错误角色、未登记证书和重复决定均有拒绝测试|独立部署安全评审|
|20|多会话并发|independent_sessions_and_cancellation 验证跨会话执行、同会话排队、取消和超时|长时间压力与资源限额|
|21|默认 Desktop 内嵌主机|Linux 单可执行启动、凭据生成、设备邀请/授权与退出离线通过（S108）；Windows GNU 编译通过|当前版本 Windows/macOS 安装与移动真机连接|
|22|Kettu 式桌面工作台|一级入口、九窗格、模型配置、项目授权、插件、文件恢复、会话任务/侧聊/产物和浏览器通过；首条消息可引用项目/主机记忆；Desktop 93 项单测及 Linux Xvfb 二十场景通过（S111）|跨 DPI、其他系统及 Kettu 0.2.x 新增交互验收|
|23|Git 安全推送|仅推送当前分支既有 upstream；真实 bare remote 验证审批前零写入、批准后精确 HEAD、非快进拒绝、配置变化失败及凭据脱敏；Linux Desktop 场景通过|真实 HTTPS/SSH 托管远端、PR 创建/更新、标签推送与复核到执行间的外部并发变更|
|24|Kettu 0.2 高频桌面交互|总览停止/归档、筛选批量归档、提示词暂存/交换/撤销、`/side`、侧聊模型选择与空闲侧聊 Agent 切换/一键切回（S112/S117/S119；Desktop、存储/执行单测及 Linux 真实窗口通过）|跨主机总览、批量停止专项真窗口、侧聊浮窗/拖拽；批量停止已有实现和 Desktop 状态测试，Kettu 内部实现未验证|
|25|两栏收件箱与直接处理|真实等待状态、精确目标、Agent/工作流回答和审批权限由协议、Server、Desktop 及 Linux 窗口场景覆盖；阅读状态可逐项撤销（S113）|跨主机聚合和领域操作撤销|
|26|持久化 Later|SQLite v21 按设备保存；预设/改期/取消/独立撤销、到期心跳恢复、LaterList 失败保留快照和过期撤销清理由存储、Desktop 与 `--inbox-later` 验证|跨设备同步策略、自定义日历时间与跨主机聚合|
|27|移动端协议与权限对接|Android Robolectric 20 项（含 bare push、失效项目、Viewer）；HarmonyOS 合约/HAP；iOS fixture、源码和包配置检查通过（S114）|macOS/Xcode、Android/HarmonyOS 模拟器与真机、后台恢复、推送及发布签名|
|28|Harness 目录与发现|统一注册表、安装状态/版本/路径、搜索、重扫与安装提示通过；Pi 基础文本和 JSON/RPC 边界明确；`agents` 和 `harness` 窗口场景通过（S115）|安装/更新执行、完整 JSON/RPC、账号管理、更多 Harness 与真实在线供应商验证|
|29|本机 Provider 编辑|存储、目录、Desktop 与 CPUI 测试覆盖预填、只读名称/类型、密钥保留/替换/清除、地址变更保护、原子回滚、缓存清理与权限；Linux `--providers` 已复跑首次配置、流式对话、编辑拒绝、清除密钥和历史保留（S116）|Windows/macOS 真实窗口与真实供应商账户另验|
|30|桌面项目、侧栏、总览与文件面板|项目目录复用保留草稿和原权限，会话组合筛选、右键确认、总览直接回答及 Markdown/CSV/TSV 原文与预览由 Desktop/Server 回归覆盖；Linux `--board --direct-answer` 通过（S118）|Windows/macOS 项目与文件交互、其他 DPI 和平台 PDF 渲染另验|
|31|筛选会话批量归档|跨页组合筛选、非空闲排除、陈旧整批中止、Viewer/离线、25/26 项队列边界及实际结果聚合计数通过；Linux `--overview-actions --batch-archive` 通过（S119）|跨主机批量、批量停止及大规模长期运行另验|
|32|新会话草稿与暂存快捷键|Kettu 0.2.1 真实 X11 操作确认草稿标记、直接返回、Alt+Shift+S 和恢复；Aster 复用原暂存状态机，文本/上下文、空输入、Viewer、原对话框及 Linux `--stash --draft-shortcut` 通过（S120）|其他操作系统快捷键冲突、可编辑快捷键与跨设备草稿同步另验|
|33|设置、键盘流与首页任务组|设置过滤/空态/Ctrl+F、Ctrl+O 权限、无项目与 Create 保护、侧栏可见顺序、分屏焦点及 dense/最小高度由 Desktop 覆盖；Linux 键盘 parity、首次记忆、暂存、Provider、九窗格和模型场景通过（S121）|macOS/Windows 实机按键、可编辑快捷键及跨 DPI 视觉另验|

## 可复查的入口

- [真实 SSH 和双层 TLS 回环](REMOTE_TESTING.md)与 [Server 测试](../apps/server/tests/runtime.rs)。
- [桌面交互](../tests/desktop.py)、[Android 模拟器](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/smoke.sh)、[iOS 模拟器](https://github.com/NEO-ASTER-AI/Aster-iOS/blob/main/smoke.sh)、[HarmonyOS 协议](https://github.com/NEO-ASTER-AI/Aster-HarmonyOS/blob/main/tests/harmony-contract.mjs)。
- [安全边界](SECURITY.md)和[数据库恢复](SERVER_DAEMON.md)。断线、服务重启和快照还原是三个独立场景。

## 下一轮真机复测

为每台测试设备创建独立、短期的邀请，先验证低权限请求被拒绝，再从直连管理员界面授予相应角色。使用无敏感信息的独立 Git 仓库并记录版本、设备系统、连接方式和事件序号。让一台设备提交修改，另一台审批。中途切换网络，确认磁盘写入只发生一次。重复提交、令牌撤销或内容变更时必须拒绝。不向移动端分发管理员主令牌。证书、令牌、一次性邀请码及真实源码不应出现在截图和日志中。
