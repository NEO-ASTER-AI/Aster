# Aster

Rust 工作区，当前版本 0.1.0 开发中。同一套 Server 核心持有数据和任务：CPUI Desktop 默认在进程内启动它，也可连接独立部署的 Server；Relay 提供可选的出站隧道。现有范围和验收缺口见 [矩阵](docs/FEATURE_MATRIX.md) 和 [测试记录](docs/TESTING.md)。

## Desktop 快速启动

安装包只需要 `aster-desktop` 一个可执行程序，不要求另行安装或启动 Aster Server。从源码构建需要 Rust 1.100.0、C 工具链以及桌面系统依赖：

~~~sh
cargo build --locked --release -p aster-desktop
target/release/aster-desktop
~~~

未设置 `ASTER_URL`、`ASTER_TOKEN`、`ASTER_CA` 或 `ASTER_IDENTITY` 时，Desktop 自动完成以下工作：

1. 在当前用户的数据目录创建 `host/host.toml`、`host/host.token` 和 SQLite 数据库。Unix 上目录和凭据分别使用 0700、0600 权限。
2. 选择并持久化一个回环端口，自动生成主凭据，在同一桌面进程内启动 Server 核心。
3. 从 PATH 自动注册 Agent：claude 对应 `claude-code-acp`，codex 对应 `codex-acp`，gemini 对应 `gemini`，codex-app 与 codex-cli 对应 `codex`，claude-cli 对应 `claude`，Pi 对应 `pi`。Pi 通过 `--mode rpc` 长驻 JSONL 驱动完整接入：默认开启跨回合原生 session 恢复，提供流式文本、思考与工具详情时间线、工具进度、模型与思考强度选择、steer 插话与中断；未显式配置 `[access.<agent>]` 时内置工具全部声明给模型（对齐 Kettu），按权限胶囊档位在运行时放行或转 Composer/收件箱审批后执行；显式配置 `[access.<agent>]` 时 ACL 作为权限上限收敛。无项目新会话默认使用数据目录下独立的 `scratch-*` 子目录，已跑过的会话保留原目录。
4. 自动连接为「这台电脑」。完整退出 Desktop 时本机主机随之停止，移动端不能继续控制；再次启动恢复原配置、会话和端口。

「Harness」页按已接入与已安装/未安装展示程序、版本、路径、协议和安装提示，可搜索并重新扫描；安装和更新不会自动执行包管理器，当前仅提供安装方式。

创建任务仍需安装并登录一个受支持的 CLI 或 ACP Agent。没有检测到 Agent 时桌面仍会启动并显示分步引导，不再要求先手工启动服务。侧栏「新建会话」（Ctrl/⌘+N）直接进入首页 Composer 草稿，无须预填标题；项目右键菜单按 Kettu 分组提供新建会话/定时任务、置顶、打开方式、导入、归档与移除等操作。输入任务选择项目与 Agent 后发送（Enter 或 Ctrl/⌘+Enter，可在设置中调整），Aster 自动创建会话并迁移已选择的附件及项目/主机记忆引用；托盘「对话 | 工作流」切到工作流时首条任务直接启动所选工作流。

界面按 Kettu v0.2.1 工作台组织：侧栏一级入口为「总览」（与收件箱同位分段切换）、「产物」、「定时任务」、「市场」和「用量」；「工具」顶栏菜单收纳工作流、文件、Git、终端、浏览器、手机投屏、远程桌面、设备与授权、Harness、分屏、深浅色与设置。会话右侧提供 8 类插画工具启动台与多标签面板。偏好设置支持搜索和 16 项快捷键录制改键（立即生效并持久化）。

新建会话存在草稿时，侧栏显示「草稿」并可从其他页面直接返回。Composer 的「暂存」可在内存中保存并恢复完整提示词、附件、记忆和模型选择，支持无丢失交换与清空撤销；按 Alt+Shift+S（macOS 上为 ⇧⌘S）可直接暂存当前输入，内容不写入偏好文件。宽屏新会话首页将问候与 Composer 作为居中的任务组。偏好设置支持搜索；Ctrl/⌘+O 打开项目目录，Ctrl/⌘+Shift+N 新建无项目会话，Ctrl/⌘+Shift+[ / ] 按侧栏可见顺序切换会话，分屏时快捷键跟随 Composer 焦点。

已有会话输入 `/side 内容` 或 `/btw 内容` 可发起独立侧聊，不打断主会话；侧聊后续消息可单独选择模型和推理强度。总览卡片可直接停止运行任务或归档空闲会话，操作前会复核状态并确认。两栏收件箱按等待、新通知和已读分组，右侧可直接回答 Agent/工作流问题，并按权限处理审批；窄屏使用列表与详情切换。撤销仅恢复阅读状态，不撤回已提交的回答或审批。Later 按设备持久化保存，可将通知延后 1 小时、1 天或 1 周，支持改期、取消和独立撤销；到期通过现有事件心跳自动恢复，LaterList 临时失败时保留上一份已知快照。

高级设置可直接修改数据目录中的 `host/host.toml`，语法与独立 Server 相同，修改后重启 Desktop 生效。显式 Agent 配置优先于自动发现。使用 `codex-app` 连接 [Codex 双向服务](docs/PROTOCOLS.md#codex-app-server-v2--s86s88)，`codex-cli` 或 `claude-cli` 使用[原生 CLI 驱动](docs/PROTOCOLS.md#原生-cli-发现)。开发或隔离测试可设 `ASTER_DATA_DIR` 改变这个数据目录。

「设备与授权」可邀请 Android、iOS 和 HarmonyOS 连接这台电脑。移动端仍需能够访问 HTTPS 源地址或端到端 Relay，不能用回环 HTTP 代替；[配对文档](docs/DEVICE_PAIRING.md)保留证书和邀请流程。项目不附带公共中继，远端直连或自托管 Relay 端点需单独配置。

显式设置上述 `ASTER_URL` 等环境变量时，Desktop 保持原有客户端模式，不启动内嵌主机。远端地址可为 HTTPS 源地址或 [OpenSSH 主机别名](docs/REMOTE_ARCHITECTURE.md)（如 `ssh://dev:8787`），证书中继还需 `ASTER_CA` 和 `ASTER_IDENTITY`。

## 独立 Server

需要无桌面、退出客户端后仍长期在线的主机时，再单独部署 Server。以下示例用本机已登录的 Codex CLI，在当前 Git 工作区只读运行。配置中的数据路径和 Agent 路径应使用绝对路径。

~~~sh
cargo build --locked --release -p aster-server
umask 077
mkdir -p data
export ASTER_TOKEN="$(openssl rand -hex 32)"
cat > data/server.toml <<EOF
listen = "127.0.0.1:8787"
database = "$PWD/data/server.sqlite"
parallel = 2
[agents.codex]
program = "$(command -v codex)"
args = ["exec", "--json", "--sandbox", "read-only"]
protocol = "codex"
provider = "OpenAI"
cwd = "$PWD"
timeout_secs = 600
EOF
target/release/aster-server data/server.toml &
curl --retry 4 --retry-connrefused http://127.0.0.1:8787/healthz
~~~

后台常驻用 [systemd 或 Docker](docs/SERVER_DAEMON.md)。[开发](docs/DEVELOPMENT.md) · [协议](docs/PROTOCOLS.md) · [配对](docs/DEVICE_PAIRING.md) · [路线图](docs/ROADMAP.md)

## 可选工作区权限

按 Agent 名配置 [access.codex]。read_files、write_files 和 git 三项能力默认关闭；启用后分别显示文件读取、文本修改申请和 Git 面板。显式配置 `[access.<agent>]` 也会同时作为 Pi 本地内置工具的文件/命令上限。write_files 依赖 read_files。Git 写操作另需 git_write，可申请暂存、提交、分支、工作树及推送当前分支已配置的 upstream；推送仍须逐次审批，工作树目录需指向仓库外的独立绝对目录。默认工作根为 Agent 的 cwd。显式配置 shell = "/bin/sh" 将向持有令牌的用户开放服务账号的交互式终端，终端输出写入数据库。agent_commands、agent_patches 和更细权限见[接口约定](docs/PROTOCOLS.md)与[权限边界](docs/SECURITY.md)。

## 项目工作区

在 Server 配置里登记项目及可用 Agent。Desktop 可按项目筛选看板，并在新建会话时选择项目。此示例要求已有名为 `codex` 的 Agent 和目录 `/srv/checkouts/api`。

~~~toml
[projects.api]
title = "API 服务"
cwd = "/srv/checkouts/api"
agents = ["codex"]
~~~

项目会话的 Agent、文件、Git 和终端使用该目录，分支及工作流节点继承项目。项目记忆随项目 ID 保存。创建会话时选「Agent 默认目录」可使用 Agent 原先的工作目录。Desktop 的 Git 面板会同步外部变更。[功能及界面对照](docs/FEATURE_MATRIX.md#工作台操作对照)

桌面端默认使用这台电脑。要连接其他电脑，请打开「设置 → 电脑 → 添加电脑」，使用访问令牌或邀请配对。可在电脑列表中改名或切换工作区。应用保存主机名称、地址和最近位置，登录凭据与未发送草稿保留在当前窗口内存中。终端页可附加服务器已有终端，尺寸菜单可选择「保持尺寸」「适应窗口」或 80 × 24、100 × 32、120 × 42。

## 独立原生客户端

Android、iOS、HarmonyOS 已拆分为独立仓库，各自维护原生工程、CI、测试和签名流程：[Aster-Android](https://github.com/NEO-ASTER-AI/Aster-Android) · [Aster-iOS](https://github.com/NEO-ASTER-AI/Aster-iOS) · [Aster-HarmonyOS](https://github.com/NEO-ASTER-AI/Aster-HarmonyOS)。跨端状态见[平台矩阵](docs/CROSS_PLATFORM_MATRIX.md)。

## 工作室

通过侧栏的「产物」「工作流」「定时任务」「扩展」进入工作室对应页面，可编辑工作流、检查审批与运行记录、保存和分享文档，或管理[技能、自动化与 MCP](docs/EXTENSIONS.md)。MCP 和运行记录归在「扩展」与「工作流」下。原生客户端连接、配对方式与未验证的功能见[移动端说明](docs/MOBILE_ARCHITECTURE.md)。

## 在任务中引用文件和记忆

桌面输入区点加号可以选择本机文件，单面板也可拖入。服务器文件可从「文件」页点引用。记忆库支持按次选用会话、项目或服务器范围的记录。点引用项可以检查和移除，Ctrl/⌘ + Enter 发送。回复可能复述材料，不要在共享会话提交凭据。[范围和限制](docs/PROTOCOLS.md) · [首次使用工作台](docs/screens/workbench-home.png) · [真实会话工作台](docs/screens/workbench-session.png)

### S122 工作台截图

|浅色首页与 Composer|会话、工具摘要与审批卡|
|---|---|
|![首页](docs/screens/workbench-home.png)|![审批卡](docs/screens/parity-approval.png)|
|右侧工具启动台|总览与收件箱切换|
|![启动台](docs/screens/parity-side-launcher.png)|![总览](docs/screens/parity-overview.png)|
|收件箱阅读面板|深色首页|
|![收件箱](docs/screens/parity-inbox.png)|![深色首页](docs/screens/parity-dark-home.png)|
