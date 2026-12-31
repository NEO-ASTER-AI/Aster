# CPUI 调研

2026-12-28 检出 8944efe91a4b83e30a1c631d2a8bcd059ea4195c。发布缓存 v0.4.3（2026-12-21），开发树同版本号，含后续输入框滚动修复。编译取 crates.io 0.4.3。Apache-2.0，分发保留 LICENSE 和 NOTICE（含 Winc），品牌另受 TRADEMARKS.md 约束。[上游](https://github.com/DEEIX-AI/cpui/tree/8944efe91a4b83e30a1c631d2a8bcd059ea4195c) · [分发指南](https://cpui.io/zh-cn/guides/distribution/)

依据上游 CPUI 仓库 docs/zh-CN/{guide,widgets,desktop,performance,distribution,roadmap}.md 和 crates/cpui/src，不是 Aster 仓库内的 docs/zh-CN 路径。后续成功获取在线中文分发指南，复核最低系统和打包命令。CPUI 测试窗口验证了虚拟会话列表、改尺寸、深浅主题和输入动作。X11 实际窗口验证了 Server 输出显示。

|主题|源码机制|决策与待验证项|
|---|---|---|
|生命周期|app.rs 和 ui.rs，winit 驱动 App::ui，cpui-render 在 CPU 绘制|App 保存输入和选中项，Tokio 后台执行动作，Waker::wake 唤醒帧|
|布局输入|examples/hello.rs，row、column、children、text_input、Response、组合 Widget|稳定控件 ID，测试 IME、焦点、快捷键冲突|
|虚拟列表|ui/list.rs 和 examples/list.rs 按可见范围构建定高行|会话与事件虚拟化。富文本需测宽度变化、异步高亮缓存与锚点恢复|
|画布|ui/canvas.rs 的 custom_area，examples/canvas.rs，App::paint 动画|先验证命中、裁剪、缩放，再确定节点编辑器和双栏 Diff 绘制方式|
|Terminal 和编辑器|原生文本输入、copy_text / clipboard_text，file_dialog.rs 平台后端|PTY 归 Server。终端网格、代码编辑、Diff 待验证 ANSI、宽字符、选区和 IME|
|多窗口|examples/windows.rs，cpui-desktop 提供托盘、全局快捷键、单实例|各窗口单独保存 UI 状态，按 Host 和 Session 共享订阅|
|平台|macOS 13，Windows 10，Linux glibc 2.28，移动端实验性|原生移动 UI 通过 Rust 桥接。当前 Ubuntu 构建无法证明兼容 glibc 2.28|

cargo-packager 0.11.8 的 src/config/mod.rs 含 product_name、binaries、identifier、out_dir、binaries_dir、resources。独立 Packager.toml 已通过该版本的 schema.json 和 Linux 实际打包。AppRun 在缓存中的模式为 0764，打包脚本在独立缓存调整为 0755。Mac 配最低 13.0、APP/DMG、签名公证和 stapling。Windows 用 NSIS/WiX。Linux 需 X11、XKB、Wayland、Fontconfig，在老 glibc 上构建 deb、AppImage 和 pacman 包。

## 桌面实现

主窗口和附加窗口各自持有 Host 客户端、Tokio 后台线程、有限容量通道及当前选中项。渲染循环只消费投影。工作区用 resizable 组合两套桌面状态，窄于 1060 时隐藏副面板，窄于 875 时侧栏改为 sheet。独立写线程保存主题、侧栏宽度、分栏宽度、当前会话 ID、项目，以及各主机的名称、地址、最近会话和项目；令牌与草稿不写入偏好。应用启动从 status.cursor 建立观察点并读最新看板，终端附加单独读取会话回放。事件长轮询触发重新读取，尚未实现大型历史逐轮增量缓存。

会话和消息用定高或估高 list。pulldown-cmark 转换段落、列表、代码块和基本样式，单轮显示受 64 KiB 和块数限制，复制保留完整内容。内联 HTML 按文本处理。similar 在后台生成审批差异，代码高亮采用常见关键字的简易规则。配对二维码由 qrcode 编码并转换为 CPUI Bitmap。

## 工作室

工作流设计器用 CPUI Canvas 绘制连线和节点，选中节点后通过属性表单修改连线。工作流定义保留在窗口内直到显式保存。会话、运行游标与产物版本都从 Host 读取。文档预览在后台解析，图片式画布仅绘制数据定义的矩形，表格和幻灯片分页，HTML 仅显示源码。导出由后台写入新文件，已有文件不会被覆盖。

## 真实窗口截图

以下截图取自 Linux X11 窗口，均为 2026-12-29/30 的历史批次（S109 工作台重排之前），只证明对应功能路径，不代表当前界面布局。独立 Server 使用临时 Git 工作区、Shell、Rust 工具链和系统命令产生输出。生成式模型联调单独记录在 [测试记录](TESTING.md)。当前工作台见文末 S109 截图。

|工作流编辑|版本化产物|
|---|---|
|![选择节点与编辑模板](screens/designer.png)|![查看交付文档](screens/artifact.png)|
|![深色双会话](screens/split.png)|![窄窗口审批](screens/compact.png)|

## 输入与分屏 · S46–S48

欢迎页用 Canvas 绘制自有图形，按窗口宽度切换双栏和单栏。消息列表按可用面板宽度切换工具栏，当前会话正文最大 1120 逻辑像素，首次工作输入区最大 820，用户消息气泡在 310–680 范围内按宽度调整。文件选择器使用 CPUI 的 open_files，单面板还可拖入文件。解码、生成缩略图、摘要和远端下载均在后台，草稿和记忆正文不写入偏好文件。支持从当前工作区选择文件，工作区下载仍受其自身的 1 MiB 限制。

CPUI 0.4.3 中多行编辑器会声明 Enter，单纯检测 shortcut_pressed 无法在有焦点时覆盖它。先比对上次文本框 Response 与当前焦点，只在按下 Ctrl/⌘ + Enter 时使用 take_key。分屏不接受无焦点的发送快捷键。两个面板的对话框、附件和文件选择器使用单独的键。已在 cpui-test 验证左右焦点、回车换行及右侧记忆抽屉唯一性。

[首次连接](screens/welcome.png) · [一次性邀请](screens/pair-welcome.png) · [引用确认](screens/context-draft.png) · [分屏](screens/dual-dark.png)

## 工作台、收件箱与用量

[宽屏工作台](screens/session-board.png)与[紧凑深色窗口](screens/compact-pins.png)运行于 Xvfb。看板每页最多渲染 12 个会话，筛选按最近任务、标题、Agent 和状态组合。已暂停且仍有任务的队列计入排队，待处理是审批与工作流提问之和。会话对应多个问题时，卡片打开最近一次提问，其他记录可在收件箱或工作室查看。

[用量图表](screens/usage-fixture.png)使用隔离测试 CLI 按协议上报的样本，仅验证统计和渲染。后台任务请求 Server，按会话及时间范围丢弃过期结果。Canvas 支持悬停、点击和前后日按钮。累计模式不展示有界日历。

### 回合进度

composer/progress.rs 在可见回合中绘制分段条。计划数据来自后台 history 刷新。每个窗格独立保存查看的任务 ID，右侧 Sheet 按当前任务数据重绘，不保留旧快照。状态含文字和图标，失败优先显示。收起详情不改变消息列表高度。[浅色详情](screens/desktop-progress.png) · [深色摘要](screens/desktop-progress-dark.png)。

## 当前工作台 · S108–S115

Desktop 默认由 `managed.rs` 生成配置和私有凭据，在同一进程内启动与独立 Server 相同的 `Service`；外部 Server 仍是可选的长期在线部署。`navigation.rs` 组织一级入口、主机、项目与扁平化虚拟会话树，窗口高度低于 650px 时只折叠一级入口为下拉框，主机/项目/会话树仍保留。

`home.rs` 的首次发送先创建会话，`main.rs` 使用 `launch_prompt` 和 `launch_session` 绑定返回的真实 ID，再由 `Composer` 迁移附件和已选记忆并提交首条消息。新会话通过 `draft_memory` 读取项目/主机记忆，不预建空会话；切换目标会清除失效项目引用，过期回包不会串入新目标。并发活动会话不匹配时不会误发，权限变化会清理待发状态，默认窗口为 1240×820、最小 560×480。

|首次工作台|真实会话与附件记忆|
|---|---|
|![当前首次工作台](screens/workbench-home.png)|![当前真实会话工作台](screens/workbench-session.png)|

以上两图来自 S110 Release 的 Linux Xvfb 验证，旧图保留在上方各历史功能批次中。S111 新增以下 Debug 当前源码证据：

|首条消息选择记忆|Git 推送等待审批|
|---|---|
|![首条消息选择记忆](screens/first-memory-selected.png)|![Git 推送等待审批](screens/git-push-pending.png)|

两图均来自隔离测试数据。首轮记忆场景核对了真实 Agent 输入；Git 场景在批准前确认 bare remote 无引用，批准后核对精确提交并刷新界面。

S112 的当前源码截图另见 [总览停止确认](screens/overview-stop-confirm.png)、[提示词暂存与交换](screens/stash-swap-ready.png) 和 [侧聊模型选择](screens/side-command-model-menu.png)。总览在确认前复核任务与工作流状态；暂存恢复完整上下文；侧聊模型菜单不提供 Agent Handoff 分支；Agent 切换由侧聊面板独立控件完成（S117）。

S113 的两栏收件箱见 [等待/新通知/已读分组](screens/inbox-two-column-groups.png) 与 [保留写失败提示](screens/inbox-write-rejected.png)。右侧直接处理不切换主会话，错误不会在自动刷新时消失；同一工作流仅最新提问进入等待列表。

S114 的 [Later 与等待提示](screens/inbox-later-waiting-list.png) 展示独立稍后分组、预设时间和等待状态。LaterList 瞬时失败保留上一份快照，自然到期清理过期撤销提示并恢复通知。

S115 的 Harness 页面见 [浅色目录与 Pi 版本](screens/harness-light-1240x820.png) 和 [深色窄窗目录](screens/harness-dark-560x700.png)。已接入 Agent 与目录按安装状态分组，提供搜索、重扫和安装方式；Pi 明确标注基础文本与 JSON/RPC 待接入，不伪装成完整适配。
