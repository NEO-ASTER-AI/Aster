# 接口约定

HTTP JSON /v1，Bearer 认证。Session、Task 使用小写标准 UUID。客户端为每次提示生成请求 ID，重试复用原 ID 和内容。事件按 seq 升序，after 为排除游标，支持按 session 限定。仅在处理后推进游标。长轮询超时返回空列表，客户端重试。各过滤条件分别维护游标。

## 调用方式

GET /healthz 返回 ok。POST /v1/call 使用 Content-Type application/json 和 Authorization: Bearer 后接令牌。请求对象包含 method，响应为 type 与 data，ok 无 data。失败使用 HTTP 状态：缺失或错误认证返回 401，角色禁止返回 403，业务调用失败通常返回 400，快照内部错误返回 500，超限请求体返回 413；JSON 提取错误由 Axum 返回。`/v1/shared` 不可用或校验失败统一返回 404。

|method|附加字段|结果类型|
|---|---|---|
|status|无|status，含版本、游标、Agent 目录及可选的 runtime|
|control_agent|agent、revision、action|ok，见下文的调度控制|
|sessions|无|sessions，含归档|
|create|title、agent、可选 project|session|
|worktree_options|agent、可选 project|worktree_options，含服务端认可的 id、name、branch|
|create_in_worktree|title、agent、可选 project、worktree|session；worktree 为 64 位选择 ID，服务端重新核对，过期选择返回 400|
|rename、fork|session、title|session，Fork 复制已完成轮次，并继承 project 和 v14 checkout|
|archive|session、archived|session|
|submit|session、id、prompt|task，提示最多 65536 字节|
|history|session|history，含审批 ID 和内容、steerable 和可选的 steering 数组|
|steer|session、task、id、text|ok，表示请求已存入，送达状态由历史和事件反映|
|cancel|id 为任务 ID|ok|
|decide|id 为本次审批 ID、allow 布尔值|ok；Agent 与工作区审批均为单次决定|
|approvals|session|approvals；按会话返回最近 50 条文件、Git、工作流或 MCP 审批|
|devices|无|devices；设备账本与 pending、active、revoked、expired 状态|
|pair_start|name、certificate|pairing；返回设备与一次性六位短码|
|pair_confirm|id、code|device；短码五分钟过期，连续五次错误失效|
|pair_revoke|id|device；撤销后拒绝该证书的新连接|
|events|after、可选 session、wait_ms|events，每页最多 128 条，最长等待 25 秒|

~~~json
{"method":"events","after":0,"wait_ms":20000}
~~~

文本驱动每轮起一个进程，stdin 写入完成轮次和新提示，stdout 要求 UTF-8。ACP 驱动按行解析 JSON-RPC，依次 initialize、session/new、session/prompt，仅接收 v1，处理文本、计划、工具状态和单次审批。未启用或不支持原生恢复时，按最近完整轮次重建最多 512 KiB 的上下文。取消和超时终止进程。未知的双向请求返回 -32601。

ACP 按会话的 Agent 配置声明 fs.readTextFile 和 fs.writeTextFile。文件请求使用工作区内绝对路径，兼容相对路径，拒绝越界。读取支持一基 line 和非负 limit。fs/write_text_file 要求请求 ID，按原内容生成 edit 或 create 审批，创建时 before 为 null。只有审批通过且落盘成功才回复空对象。失败返回 JSON-RPC 错误，允许本轮继续。FileChanged 和文件审批结果事件携带发起任务 ID。ACP Agent 发起的原生 Subagent 和终端回调待接入。

可选 `[discovery]` 配置包含 `cwd` 和 `agents`，缺省 agents 为空。注册表包含 claude（claude-code-acp）、codex（codex-acp）、gemini（gemini --experimental-acp）、codex-app（Codex app-server）、codex-cli、claude-cli 和 Pi。扫描会搜索 PATH 及常见用户 bin 目录，检查执行位并规范化路径。只有白名单命中的程序会执行固定 `--version` 探测（短超时、无 shell）；其他目录项只做文件检查。显式 `[agents.NAME]` 优先于同名发现项；发现不代表供应商账号或模型已验证。

`status.data.harnesses` 返回注册表的安装状态、版本、路径、协议和安装提示，供 Harness 页面分组。Viewer/Reviewer 等低权限设备不返回绝对路径。Pi 使用 `pi --mode rpc` 的 JSONL RPC 驱动（protocol 为 `pi-rpc`），默认带原生会话续接；工具、扩展和会话参数由运行时按有效 access 注入。重扫只更新发现项，显式配置与本机手动 Profile 不覆盖，历史会话保留。旧默认配置只做一次性迁移并原子写回，用户主动移除 Pi 后不会重新加入。

## 工作区接口

status.data.access 按 Agent 返回 `Capabilities`：files、write_files、git、git_updates、git_write、worktrees、worktree_sessions、terminal 和 terminal_snapshots。workspace 请求包含 session 和 action。Server 根据会话项目和 Agent 权限确定目录并校验操作。Viewer 的 terminal/write_files/git_write/worktrees/worktree_sessions 能力会被裁掉，历史中的 steerable、questions、files、memories 以及审批正文不可见；终端和权限事件以 Redacted 占位但保留游标。

服务配置的 `projects` 出现在 `status.data.projects`，列表项包含 `id`、`title` 和 `agents`。客户端使用 `create.project` 选择项目，`search.project` 限定检索范围。会话摘要在有项目时返回 `project`。省略 `create.project` 时使用 Agent 默认目录。分支、交接、复制和工作流的 Agent 节点继承项目。已有会话的项目 ID 绑定原目录，迁移到新目录需登记新 ID。

~~~json
{"method":"workspace","session":"会话 UUID","action":{"op":"list","path":"."}}
~~~

右侧工作区边栏（文件、Git、终端）在未创建会话或查看其他项目时调用 `project_workspace`：`project`（可空，空表示 Agent 默认目录）与 `agent` 定位项目根目录（Server 校验 `agent` 属于该项目且目录可用），`action` 与 `workspace` 相同并复用同一角色权限矩阵与项目 `ProjectAccess` 覆盖。读操作直接返回结果；文件写入与 `git_write` 要求 `can_review()`（`reviewer` 及以上角色，入口 `permits` 校验，`operator` 返回 403 以防绕过会话审批）并通过 `write_files`/`git_write` 策略校验后直接执行返回 `ok`（不创建绑定会话的审批行）；会话专属轮次恢复操作（`restore_file_change`/`preview_turn_files` 等）拒绝执行。项目终端以项目目录为 owner 管理，不回写 session `events` 表，客户端通过 `terminal_screen` / `observe_terminal` 轮询全量快照（`after` 为内存单调版本号）。旧版主机收到未知 `method` 会返回 400，不会误执行。

~~~json
{"method":"project_workspace","project":"项目 ID","agent":"pi","action":{"op":"git_status"}}
~~~

|action.op|操作参数|返回|
|---|---|---|
|list、read|path，限根目录内相对路径|files 或 text，最多 10000 项或 1 MiB UTF-8|
|write|path、content、expected|approval；原文件须等于 expected，最多 1 MiB，需 write_files|
|git_status、git_branches、worktrees|无|text|
|git_diff|staged 布尔值|text，所有 Git 操作限制 4 MiB、15 秒|
|observe_git|view 为 status、changes、staged、branches、history 或 worktrees，可提交上一版 revision|git_snapshot。revision 变化时返回 text。agent 的 git_updates 声明此方法|
|terminals|无|terminals，当前会话的活动 ID|
|terminal_screen|id|terminal_screen，活动终端当前画面|
|observe_terminal|id|terminal_screen，含 closed。终端结束后可读取 Server 内存中保存的最终画面|
|open_terminal|rows、cols|terminal，ID 由 Server 分配|
|resize|id、rows、cols|ok|
|input|id、data，UTF-8 字符串，最大 65536 字节|ok|
|close_terminal|id|ok|

write 不保持 HTTP 请求等待用户。它先返回 pending 审批；decide 同意后才重新核对 expected，并在同目录同步临时文件后原子替换。审批期间发生外部修改会标记 failed 而不覆盖。拒绝为 rejected，成功为 completed；Server 重启会把未完成的 pending/approved 标为 interrupted。每个会话最多 32 个 pending/approved 请求。新建使用独立操作。

TerminalOutput 事件的 text 是含 id 和 base64 的 JSON 字符串，TerminalClosed 含 id 和 exit。每个终端累计输出上限 16 MiB。Desktop 可按窗格自适应尺寸，也可保持当前行列或选用固定尺寸。Agent 的 terminal_snapshots 字段声明 observe_terminal 能力。桌面附加终端时先请求画面，后续收到该终端的输出、尺寸或退出事件时再刷新。Server 在内存中保留最近 8 张最终画面，每张文本最多 256 KiB。Server 重启后，可从历史事件读取旧终端已保存的输出。

## 设备凭据

status.data.role 指示当前权限。管理员用 invite(role)、authorize_device(id,fingerprint)、device_role(id,role)、pair_revoke(id)、audit、purge(session)。已授权的令牌设备用 rotate_token。POST /v1/pair 的入参和安全要求见 [设备入网](DEVICE_PAIRING.md)。未认证返回 401，角色禁止返回 403。所有响应带 Cache-Control no-store。

## 会话工作台

- board 先按置顶顺序倒序，再按最近活动倒序，含 parent、origin、pending、queued、paused、state、preview、pinned、artifacts、questions、question_run、active_workflows、current_task。active_workflows 统计 ready/running/approval/question 工作流（含已暂停）；current_task 只在 running/cancelling 时返回，旧 Server 缺省为 None。search(query,archived?,session?) 对标题或消息按词做大小写不敏感字面检索，查询最多 512 字节、12 个词；跨会话至多 100 个，单会话只查消息，至多 500 个轮次。单词须在同一个字段内命中。
- pause_queue(session,paused) 不影响已运行轮次。edit_queued(id,prompt) 和 prioritize(id,interrupt?) 只修改排队项。interrupt 为真时请求取消当前轮，并恢复这个会话的队列。它不会把内容直接注入已运行的模型。
- branch(session,agent,title,kind,prompt?) 创建分支。subagent 使用独立上下文，side 和 handoff 复制已完成轮次。提供 prompt 时同事务排队。新增分支不会让源会话停止运行。
- archive 前须清空待处理任务、审批及 ready/running/approval/question 工作流（包括已暂停运行）；worktree 会话还须关闭打开的终端。delete(session) 只把归档会话送入 trash。restore(session) 恢复。历史事件在回收站中继续保留，移动到回收站不能用于擦除敏感数据。需要不可恢复的永久删除时（仅 `Admin` 角色，含本机管理员令牌）调用 `purge(session)`：会话子树（`parent` 后代）必须全部空闲且无打开的会话终端；在一个 SQLite 事务内按外键子先父后顺序永久删除会话、后代子会话及其任务、消息事件、审批与工具结果、提问、steering、附件关联、用量、产物与版本/评论/分享、routines 与运行记录、workflow 运行与步骤、原生 session 绑定、bot 会话/运行引用、`model_requests`、文件变更和通知覆盖/延后记录，提交前写 `session_purged` 审计并插入一条 `session=NULL` 的 `AgentControlChanged` 事件推进游标唤醒长轮询。任何一步失败整事务回滚；不删除磁盘上的项目文件，也不触碰外部 Agent 目录中的原生 session 文件。
- pin(session,pinned) 为全主机同步操作，要求运行权限。重复设为相同状态不会重新排序，归档或删除后取消置顶。
- inbox 返回最近 100 条通知，mark_read(through) 单调推进本主体的已读位置，set_notice(seq,seen) 单独覆盖一条通知。后续批量标为已读会清理范围内的覆盖。Notice.waiting 按当前问题、审批或工作流状态计算，而不是按事件类型永久标记。Agent 提问的 reference 是问题 ID，审批请求是审批 ID；工作流通知携带运行 ID，评论通知携带产物 ID，新评论另有版本号。旧评论缺失版本号时打开最新版本。旧 Server 可省略 waiting/reference，Desktop 此时只保留跳转，不猜测直接处理目标。
- `later(seq,until?)` 设置、改期或撤销当前主体对一条通知的 Later；`until` 为未来 UTC 秒且最多 30 天，None 幂等撤销。`later_list` 返回 `Snoozed` 列表，按到期时间排序。Status.later 表示支持能力，Status.now 提供 Server 秒级时钟。活跃 snooze 在主 Inbox 的 100 条窗口前过滤，SetNotice/MarkRead 不删除 snooze；到期后读时自动恢复，不生成事件。旧 Server 缺省 later=false/now=0，客户端不调用新方法。
- usage_report(session?,days) 按 UTC 日历取含今天的 1 到 366 天，返回 rows 分组和 timeline 连续日序列。同一事务采用同一日界。无记录日 turns 为零、费用为空。usage(session?,since?) 按配置的 Agent、提供方、模型分组。since 为 Unix 秒。只有实际报告的用量进入统计，不完整费用返回 null。
- `control_agent` 要求 maintainer 或 admin。新工作树的基准目录按顺序解析：开发工具页设置的 `worktree_root`（绝对目录）、`host.toml` 的 `access.worktrees_dir`（需 git_write，且目录须在仓库外）、项目根旁边的同级 `<项目目录名>-worktrees` 目录；新工作树路径必须在该基准目录的直接子级、仓库目录之外。`create_in_worktree` 的 `worktree` 传 `"new"` 时按项目分支模板新建分支与工作树；其余工作树选择 ID 由服务端生成，不能由客户端伪造路径。Desktop 已在已有会话的 Git 面板与「项目设置 › 工作树」提供工作树新建会话入口并有 UI 单测；有效 ID 重查、过期 ID 和角色边界另由 Server 集成回归核验。
- `repo(action)` 面向「打开项目」对话框的 GitHub 仓库检索与拉取，**仅 `Admin` 角色**（`Role::permits` 与 handler 双层校验），走后台任务不阻塞普通会话请求：`search(query)`（回传 `query` 供客户端忽略防抖输入期间的过期响应）通过主机上的 `gh` CLI 检索仓库（空 query 调 `gh repo list` 列出我的仓库含私有库；非空调 `gh search repos -- <query>`，两者 JSON 字段分别为 `nameWithOwner` / `fullName`；12 秒超时；未装或未登录 `gh` 时返回提示不报错，可直接粘贴地址）；`clone_start(id, url, parent_dir)` 校验 URL 白名单（仅接受 `owner/repo`、`https://github.com/<owner>/<repo>(.git)`、`git@github.com:` 或 `ssh://git@github.com/` 的两段安全字符，拒绝 `file://`/`ext::`/`-` 开头参数/带账号密码或子路径 URL）与目标父目录（必须已存在且为目录，同名目标必须不存在或为空，绝不覆盖非空目录），校验 `allow_project_registration` 后启动后台 `git clone -- <规范化URL> <目标目录>`（不经 shell、`GIT_TERMINAL_PROMPT=0`、`GCM_INTERACTIVE=Never`、token 不进 URL 或 argv、5 分钟超时、watch 取消随 future 丢弃杀子进程，失败/取消时仅清理本次新建的目标部分目录，Windows 下自动剥离 `\?\` verbatim 前缀供 Git for Windows 使用）；`clone_status(id)` 轮询状态，`clone_cancel` 取消当前拉取。拉取成功后客户端自动调用现有 `RegisterProject` 走原项目登记与打开流程，登记失败可在目录未改动时直接重试登记而不重复克隆。审计记录 `repo_clone_requested`/`repo_clone_cancelled`，URL 与错误输出经 ANSI 与 token 特征脱敏。
- `bot(action)` 持久 Bot 域：读操作（`list/get/sessions/tasks/memory_list/files/file_read/audit_log`）任意已认证角色可用（其中 `list` 对非本机控制面主体 `actor.id != "admin"` 过滤 `private_bot` 与 `local_only`，与详情访问限制一致）；`send/new_session` 与记忆写操作要求 `can_run()`；`create/update/save_settings/set_agent/delete/set_status/webhook/test_ssh/export/browse_workspace` 仅 `Admin`。`create` 接受 `name`、`role_md`、`agent`、可选 `model`/`avatar` 与可选 `options`（`handle`、`description`、`reasoning_effort`、`authorized_projects`、`ssh_host`、`ssh_user`、`ssh_port`、`workspace_path`）。显式 `handle` 归一为小写并校验 `^[a-z0-9][a-z0-9_-]{0,31}$` 且全库唯一；未传 `options.handle` 的旧调用方沿用自动唯一别名。`description` 留空时从 `ROLE.md` 首个正文句提取（最长 240 字，单行），保存在 `settings.description`，后续修改职责不会覆盖简介。`authorized_projects` 只接受当前已登记、目录可用且支持该 Bot Agent 的项目并去重；`new_session` 新增可选 `project`，非空时必须在 `settings.authorized_projects` 内且创建带 `project` 的真实会话，否则返回 400。`create` 的所有身份、设置与主会话字段在同一 SQLite 事务落盘，失败不留下半配置 Bot。服务端 Bot 的 SSH 主机/用户按安全字符白名单校验，拒绝 `-` 参数注入。数据库 schema v27 在 `bot_sessions` 增加 `own_workspace`：新建 Bot 关联会话写 `1`（无项目会话的工作目录使用 `bots.workspace` 当前生效路径（默认自动工作区或自定义工作区），项目会话使用授权项目根），v27 之前已有行默认为 `0` 并保持原有 scratch/默认目录与原生日会话 header cwd，避免续接校验失败。`ROLE.md`、记忆、技能、授权项目路径和 SSH 目标会注入任务提示，上下文总预算预留任务正文空间（上限 65000 字节），不会挤掉任务本身。注意 Bot 项目与 SSH 配置不是操作系统沙箱，文件、命令与外部工具仍受 Agent ACL、权限模式和审批门约束。桌面侧栏在存在服务端 Bot 时显示 `Bot` 分组与计数，无 Bot 时管理员显示 `新建 Bot` 入口；创建页对齐 Kettu 的头像/名字/@代号、Agent/模型/推理强度、职责示例与首句自动简介、自动工作区、项目与 SSH 资源卡以及固定底栏；未提交草稿离开页面后保留，`取消` 或创建成功才清空，提交中有 `create_pending` 防重并内联显示失败原因。原本地「角色档案」仍可从 Bot 页切换进入，但不再是默认 Bot 页。
- Bot 自定义工作区：`create.options.workspace_path` 与 `BotSettings.workspace_path` 为可选绝对路径（`null`/缺省表示自动目录），路径位于 Bot 所在主机，仅 `Admin` 可创建或修改。服务端规范化 canonical 路径并更新 `bots.workspace`，保留已有目录权限并写入 `ROLE.md`；拒绝文件系统根目录、与 Aster 数据目录或其他 Bot 工作区重叠、内容不一致的已有 `ROLE.md`、以及 Bot 存在排队/运行任务时的目录切换。切换 cwd 会清除无项目且 `own_workspace=1` 的 Bot 会话的 `native_sessions` 绑定，让下一次任务在新目录开启新的底层 Agent 上下文，应用内历史保留。原目录文件不搬移，删除 Bot 仅删除 `<data>/bots/<id>` 托管目录、绝不删除自定义目录；文件列表、预览与导出读取当前生效工作区（沿用既有数量与大小上限）。
- 远程工作区目录选择：`BotAction::BrowseWorkspace { path }`（`path` 缺省为空串，表示服务器主目录）仅 `Admin` 可调用，只读列出 Bot 所在主机上的匹配子目录，不读写文件内容。服务端展开 `~`、要求绝对路径（空串/`~` 指向主目录），按最后一段前缀过滤目录名（`~/` 或结尾分隔符则列目录内全部子目录；隐藏目录仅在输入段以 `.` 开头时列出），按名称排序，最多返回 200 项（扫描上限 20000 条），返回 `folder`、`parent`、`home`、目标绝对路径 `target`、`exact_dir`（`target` 是否已存在且非文件系统根目录）及 `error`。目录不存在/无权限等文件系统错误作为 `BotWorkspaceBrowse.error` 返回而不是 HTTP 400，便于弹窗内联展示。桌面新建 Bot 与设置「工作区」的「选择文件夹」在本机托管 Server 用系统目录框；远程或非本机托管 Server 打开远程目录弹窗，支持防抖（150ms，忽略过期响应）输入补全、点击目录行进入、上级/主目录/刷新导航及选择回填；若目标子目录尚不存在（其上级目录须已存在），保存创建或设置时由 `create_custom_workspace_dir` 自动创建。
- `dev_tools(op)` 面向每台主机的「开发工具」设置页：`status`、`login_status` 任意角色可调用；`save`、`login_start`、`login_token`、`login_cancel`、`logout` 仅 admin。返回 `dev_tools_status` 或 `gh_login`；`save` 校验失败不写入并在 `dev_tools_status.error` 返回原因。`login_start` 在目标主机上以非交互参数启动 `gh auth login --web --clipboard=false`（清除 `GH_TOKEN`/`GITHUB_TOKEN` 子进程环境）解析一次性代码，桌面轮询 `login_status` 直到 `succeeded`/`failed`/`cancelled`；`login_token` 只经子进程 stdin 传递 Token，协议用 `SecretString` 防止 Debug 泄漏，错误信息经过 ANSI 清理与 Token 脱敏。`new_session_workspace`（`local`/`worktree`/`remember`）与项目 `WorktreeTemplate.new_session_workspace`（`null` 继承）控制 `Call::Create` 项目会话默认工作区：`remember` 按项目记录上次选择，非 Git 仓库、无提交仓库或缺少 `git_write` 时回退本地目录。`shell_path` 覆盖会话终端程序但不绕过项目 `terminal=false`；`background_fetch` 开启时每 5 分钟在已知项目仓库执行非交互 `git fetch --all --prune`。`Status.terminal_ctrl_copy_paste` 同步主机的终端直接粘贴开关（缺省 false）。上述设置保存在 SQLite v26 的 `host_dev_tools` 与 `project_workspace_choices` 表中，随 Server 重启加载。
- 协议 codex 采用 [Codex JSONL](https://developers.openai.com/codex/noninteractive/)，args 配置 exec、--json 和沙箱，驱动自动追加 stdin 参数。claude 采用 [非交互模式](https://code.claude.com/docs/en/headless) 的 -p --verbose --output-format stream-json。model 为可选 CLI 参数，provider 是统计标签，env 是管理员提供的进程环境。ACP 由所选 Agent 决定实际模型。resume 默认关闭，开启后仅在能力允许时恢复。ACP 使用 [session/load](https://agentclientprotocol.com/protocol/session-setup) 并跳过重放文本。恢复失败会报告错误，不自动重复可能产生副作用的操作。

## 文件和 Git 变更

workspace 新增 find(path,query)，只返回每个文件名或首处正文匹配，搜索遍历最多约 2 万项、32 MiB、200 条命中，跳过 .git、node_modules 和 target。download(path) 返回 base64 和 sha256。create_file(path,content)、remove_file(path,expected)、upload(path,base64,sha256) 需要 read_files 和 write_files 并经过审批，新建和上传拒绝覆盖。常规文件不超过 1 MiB。

git_log 返回最近 80 条。git_write(change) 要求 git 和 git_write，change.operation 为 stage/unstage 时带 path，commit 带 message，create_branch/switch_branch/add_worktree/remove_worktree 带 branch，push 无字段。push 仅适用于未处于 detached HEAD 且当前分支已配置 upstream 的仓库；审批 details 绑定精确 HEAD、当前分支、upstream remote/ref 和实际 push URL 的 SHA-256 摘要，不保存原始 URL。批准后重查快照，以固定参数和已批准的提交 ID 非强制推送，关闭钩子、标签跟随、镜像、子模块递归与交互提示，限制协议白名单以阻断 ext/fd 等危险协议，且不回显远端输出。管理工作树需 worktrees_dir 指向仓库外的独立现有绝对目录，仅限简单分支名，不强制移除脏目录。审批重查快照，仓库被外部程序并发写入仍有复核与执行之间的竞态。Git CLI 关闭本地钩子和提交签名，仅用于明确允许该策略的可信仓库。

## 工作流与产物

`method=workflow` 和 `method=artifact` 的 `action.op` 枚举见 [studio.rs](../crates/aster-protocol/src/studio.rs)。保存工作流需要审查者或更高角色。启动、暂停、取消、回答问题和维护产物需要操作员或更高角色。分享管理仅供管理员使用。工作流首次 Save 使用客户端 UUID 和 revision=0。后续 Save、Remove 带上已读修订号。Start 使用独立 request_id，重复提交相同参数返回已有运行。Runs 给出最近 100 条和每条 256 字预览，Inspect 给出完整结果与节点引用。受保护的工作流节点通过已有 decide 审批。

`POST /v1/shared` 仅接受请求体 `{"key":"…","password":"…"}`，无密码时可省略 password。成功返回 title、version、format、content。失败统一 404。分享固定到发布时选择的版本，有效期 60 秒至 30 天，可随时撤销。请使用可信 HTTPS 连接。

扩展调用使用 method=extension 和 [ExtensionAction](../crates/aster-protocol/src/extensions.rs)。工作室共用 Host 请求通道。定时与外部触发细节见 [扩展说明](EXTENSIONS.md)。

## 显式上下文 · S43–S45

- `memory` 需要 session 及 action。list 可传 query、deleted，返回至多 200 条。get 用 id。save 传 scope（session、project、host）、title、text，更新时附 previous 作为 {id,revision}。remove、undo 传 scope 和 previous，都会递增版本。仅运行者可读写会话记忆，项目及全主机修改还需维护者或管理员。具名项目按项目 ID 划分记忆，Agent 默认目录沿用规范化路径。
- `draft_memory` 供尚未创建的新会话使用，参数为 agent、可选 project 和同类 action。服务端按真实 Agent/项目解析作用域，不创建空会话；List/Get 只返回 Host 与 Project/默认目录记忆，Session 读写均拒绝。目标切换后 Desktop 清除失效的项目引用；最终 Compose 仍按已创建会话重新校验 ID 和 revision。
- `compose` 和 submit 同样要求 session、UUID 格式 id、prompt。可传 files 数组，每项为 name、标准 base64、十六进制小写 sha256。memories 是最多 12 个 {id,revision}。单次至多 8 个文件，共 4 MiB，UTF-8 文本合计至多 256 KiB。PNG/JPEG 限单边 8192 像素及总计 16777216 像素。相同请求原样重试返回同一任务，替换文件或使用过时记忆版本会被拒绝。
- `attachment` 传 session、task、index，返回 download，内容含 base64 和 sha256。history 只带文件元数据和记忆引用。viewer 无上下文读取权限。消息和 Agent 输出仍在共享会话内可见，输出可能复述材料。
- 文本和记忆以用户消息中的 JSON 参考资料传入。图片依 [ACP v1 的图像能力](https://agentclientprotocol.com/protocol/v1/content) 协商，或交由 [Codex 的 image 参数](https://developers.openai.com/codex/cli/reference/) 和 [Claude 的 stream-json 输入](https://code.claude.com/docs/en/cli-reference)。不支持图片的 Agent 返回任务失败。Codex 临时目录仅在进程正常清理时自动移除，强制终止 Server 后需检查系统临时目录。

### 活动终端画面

`workspace.action = {"op":"terminal_screen","id":"终端 UUID"}` 仅供已开启终端能力的维护者或管理员使用。返回 `type=terminal_screen` 和 `data.{id,rows,cols,lines,cursor,after}`。lines 为当前可见的纯文本行，光标位置为从零开始的 [行, 列]，隐藏时为 null。客户端先取画面，再以 after 订阅该会话事件。匹配 ID 的 TerminalOutput、TerminalResized 触发刷新，可合并并发请求。游标在读取画面前采样，重复事件仅导致一次额外刷新。退出后收到 TerminalClosed，无法再读活动画面，原始输出仍可通过事件历史追赶。

每个终端行数 1–500、列数 1–1000。所有活动画面共享 1,048,576 个字符单元预算。缩小窗口或结束会话进程会归还容量。TerminalResized 的 text 为包含 id、rows、cols 的 JSON。

## MCP 入口

`extension` 的 `services` 仅返回审查角色可读的服务摘要，保留 `servers` 字符串数组。通过 `tools` 发现指定服务的输入约束，`invoke` 返回会话中的一次性审批。批准后才发出 `tools/call`，以 `result` 和审批 ID 读回。元数据、网络限制及请求头投影见[扩展说明](EXTENSIONS.md)。

## 按 Agent 控制调度

`status.data.agent_details[].runtime` 和 cursor 在同一事务中读取。旧主机没有 runtime 时，客户端隐藏控制操作。workers 是 Server 共享槽位数，concurrency 为 null 时继承它。sessions 不含已归档及已删除的会话。active 是运行中和取消中的任务 ID，cancelling 是其中正在退出的数量。queued 包括因会话或 Agent 暂停而等待的项。approvals 统计当前 Agent 轮次的交互和文件审批。

```json
{"method":"control_agent","agent":"local","revision":0,"action":{"op":"drain"}}
```

|action.op|参数|效果|
|---|---|---|
|drain|无|保留现有执行，暂停领取后续任务|
|resume|无|恢复领取，保留会话自身的暂停状态|
|limit|concurrency 为 1 到 workers 或 null|更改后续任务的并发上限|
|stop|active 为核对过的完整 ID 数组|请求取消活动任务并暂停调度|
|restart|active 同上|取消后清除该 Agent 的外部续接记录，恢复排队执行|

每次提交携带当前 revision。相同版本并发提交只会成功一次。版本或活动清单不符返回 400，需要重取 status 并重新确认。成功时写入审计，并向全局 events 发送 AgentControlChanged。事件 session 编码为空字符串，text 是只含 agent、revision、enabled、concurrency 的 JSON 字符串。限定具体 session 的轮询不会收到该事件。收到 ok 仅表示事务提交，实际退出由 AgentStopped 和 TaskCancelled 体现。

## 执行中追加文字

`steer` 仅在 history 返回的运行任务 steerable 为 true 时可用，要求设备具备执行权限。每次请求使用小写标准 UUID，session 和 task 必须对应。单条文字最多 16 KiB，单轮最多 32 条、总计 64 KiB。相同 ID、任务与文字的重试返回 ok，不重复发给进程。审批决定使用独立接口。普通发送仍排入新轮次。

`SteeringAvailable` 通知可以补充，`SteeringRequested` 和 `SteeringDispatched` 携带请求 ID，`SteeringResolved` 的 text 是 id 和 state 组成的 JSON。终态事件后重读历史。pending 等待发送，sending 表示已预留并等待回执，injected 为 Agent 已收下，prompt_required 表示需要用户另发一轮，rejected 表示请求被拒，unsent 表示尚未发送，unknown 表示是否送达未确定。只有完成握手并声明 `_meta.steering.supported=true` 的 ACP v1 对端才调用 `_session/steering`，不自动改用提交新轮次。

### 原生 CLI 发现

`[discovery]` 的 agents 可加入 `codex-cli` 和 `claude-cli`。这两个名称与 ACP 入口独立。它们按服务进程 PATH 发现 codex 和 claude，仅使用绝对目录。重名配置报错，显式 agents 表优先。发现不会执行程序或验证登录。确认服务账号的 PATH、项目目录和已安装版本都可信后再启用。版本缺少必要参数时执行失败。

- codex-cli 采用 exec、JSONL、只读、临时会话。关闭网页搜索、子代理及记忆读取，保留 Git 仓库检查。使用 CLI 的登录状态，跳过用户配置文件。
- claude-cli 采用 print、stream-json 和部分消息，关闭内置工具与会话持久化并限定 MCP 配置。按块合并顶层文本，完整帧补上缺少的后缀，工具事件仅保留名称、标识和执行状态。真实环境还受供应商托管策略约束。

两个入口均由 Aster 重建会话上下文。要使用不同的参数与原生续接，选择显式 Agent 配置。

### Codex app-server v2 · S86–S88

可在 discovery.agents 中加入 `codex-app` 启用临时线程。独立配置示例使用服务器上的绝对路径。

~~~toml
[agents.review]
program = "/opt/tools/codex"
args = ["app-server", "--listen", "stdio://"]
protocol = "codex-app-server"
provider = "OpenAI"
cwd = "/srv/project"
timeout_secs = 900
resume = true

[access.review]
read_files = true
write_files = true
agent_commands = false
agent_patches = false
~~~

1. Server 启动一个独立子进程，执行 initialize、initialized 和 thread/start。开启 resume 时，仅在上轮成功、同配置保存了外部线程标识时调用 thread/resume。续接失败时不重放输入。新线程会重建有限历史，原生线程只发送新输入。
2. 确认目录、只读沙箱、禁用沙箱网络、untrusted 审批策略及用户审阅者后调用 turn/start。只接收本线程本回合的消息。单帧最大 8 MiB，接收数据合计 64 MiB。文本按 item ID 合并，计划、工具状态和用量分别记事件。计量从首次 total 扣除 last 作为历史基线。无法推算费用时保留空值。
3. steer 映射为 turn/steer，带 expectedTurnId。只有返回相同 turnId 才记送达。取消和超时对已知的活动回合先请求 turn/interrupt，最多等待两秒，再清理子进程。
4. 需要主机显式启用的审批见[安全边界](SECURITY.md)。当前不提供供应商登录、所有插件、全局授权或账户切换。

### Pi RPC

可在 discovery.agents 中加入 `pi` 启用。内置工具：显式 `[access]` 按 ACL 收敛 `--tools` 并置 `ASTER_PI_ACL_ENFORCED=1`；未配置 `[access]` 时声明全量内置工具并置 `ASTER_PI_ACL_ENFORCED=0` 由 `guard.js` 按权限档位运行时拦截。默认发现项为 `pi --mode rpc`，protocol 为 `pi-rpc`，provider 为 `Pi`，resume 默认开启；显式配置 `resume=false` 时运行时注入 `--no-session`。显式 `[agents.NAME]` 需提供绝对 program，缺失的 `--mode rpc` 由运行时追加；用户 args 中的 `--no-tools`、`--tools`、`--exclude-tools`、`--no-builtin-tools`、`--session`、`--session-id`、`--session-dir`、`--no-session`、`--continue`、`--resume`、`--fork`、`-e`、`--extension` 及对应短选项由 Server 拒绝，因为工具授权、会话与扩展只由 `[access.NAME]` 和运行时管理。

1. 每次任务启动一个 `pi --mode rpc` 子进程，追加 `--no-extensions --no-mcp`、按有效权限生成的 `--no-tools` 或 `--tools ...`、模型参数、session 参数以及 `-e <临时 guard.js>`。环境变量 `ASTER_PI_WORKSPACE` 为 `spec.cwd` 规范化后的实际工作区（含项目/worktree 覆盖），`ASTER_PI_ALLOW_READ`、`ASTER_PI_ALLOW_WRITE`、`ASTER_PI_ALLOW_COMMANDS` 分别对应 `read_files`、`write_files && agent_patches`、`agent_commands`。
2. 工具矩阵：无 `read_files` 时使用 `--no-tools`；只读暴露 `read,grep,find,ls`；`write_files` 仅配合 `agent_patches` 才额外暴露 `edit,write`；仅 `agent_commands` 才暴露 `bash`。`write_files` 单独开启不会暴露写工具，因为 Pi 直接落盘不走 Aster 的 `agent_write_text` 原子替换与 `file_changes` 记录。
3. 握手发送 `get_state`，取 `sessionFile` 并校验绝对路径、`.jsonl` 后缀、长度和无控制字符；`resume=true` 时必须返回持久会话文件。恢复时传入 `--session <绝对路径>`，启动前校验文件存在且首行 session header 的 `cwd` 与规范化后的 `spec.cwd` 一致，`get_state` 返回的 `sessionFile` 也必须规范化后一致；缺失、解析失败或 cwd 不符会失败任务，不静默新建或重放。只有成功完成的轮次才在任务仍 running 时 `remember_session`，失败或取消不保存。
4. 流式文本按 LF 分帧，容忍 CRLF，不把 U+2028/U+2029 当换行。`text_delta` 发送 `MessageDelta`，多 text block 与多 assistant 消息之间补换行；`text_end`/`message_end` 只补未流式后缀，不一致报错。思考流（`thinking_delta`/`thinking_end`/`message_end` 按 `contentIndex` 去重补齐后缀）携带 `elapsed_ms` 发送 `ThinkingDelta` 并持久化到 `Progress.items` 的 `thinking` 条目；助手文本实时以 `TurnText` 流入 `text` 条目（带 `msg_id`），若该消息是工具调用中间轮（`stopReason` 为 `toolUse` 或含工具调用块）则保留在 `text` 条目而不写 `MessageDelta`，若是最终回复则先发 `commit` 移除其时间线 `text` 条目、再按原分块发 `MessageDelta` 写入 `task.output`；工具事件发送 `ToolCallStarted/Updated/Completed`（`tool_execution_update` 同样转发以更新部分输出），携带归一化 `kind`、`toolName`/`name`、`args` 与 `partialResult`/`result`，聚合为 `Progress.items` 的 `tool` 条目（含状态、`elapsed_ms` 耗时、入参与结果文本，按单轮 200 条 / 512 KiB 等上限截断）存入 `task_progress` 快照并随 `Task.progress` 下发，事件表 `events.text` 写紧凑通知 JSON。`task.output` 只含提交的最终回复（首个分块去掉前导换行），桌面端在时间线下方渲染最终回复 Markdown，时间线内展示思考、工具与中间说明文本；所有内容对所有会话读者可见。用量在每条 assistant `message_end` 与 `compaction_end.result.usage` 累加 `input+cacheRead+cacheWrite`、`cacheRead`、`output` 与 `cost.total`，`agent_settled` 后一次 `record_usage`（`turns=1`）。
5. Extension UI：`confirm` 映射为 `db.approve`（单次审批），`select/input/editor` 映射为 `db.ask` 合法表单；`notify/setStatus/setWidget/setTitle/set_editor_text` 不回响应；带 `timeout` 字段、并发第二个 dialog、非法选项、超限、凭据敏感词或启动期 dialog 立即回 `cancelled:true`。取消/超时先取消 pending dialog，再发 `clear_queue`、`abort`，限时 2 秒等 `agent_settled` 或 abort 响应，随后杀进程组。
6. 模型与思考强度：`turn_choices` 用短命只读探测进程发送 `get_available_models`、`get_available_thinking_levels`、`get_state`（不调用模型）；模型编码为 `provider/id`，`reasoning_efforts` 取 `thinkingLevelMap` 非 null 等级，缺省时按 `reasoning` 与当前等级回退。`TurnOptions` 的模型与强度通过 `set_model`/`set_thinking_level` 下发，非法强度被拒绝。
7. 安全边界：guard 是 Pi 进程内扩展，不是 OS 沙箱；被批准的 `bash` 可在服务账号权限下访问任意路径与网络，`edit/write` 仅做词法工作区内路径校验与逐次审批。需要强隔离时应使用容器或低权限账号。Pi 原生工具写盘不产生 Aster `file_changes`，也不复用 `write_files`/`git_write` 的原子发布。

### Agent 提问（S89–S91）

会话内的 [ACP v1 form](https://agentclientprotocol.com/protocol/v1/elicitation) 和当前线程、回合的 Codex `item/tool/requestUserInput` 阻塞请求，统一映射到 `history[].questions[]`。字段带稳定 key、显示名称、说明、必填位、初值和可选范围。选项由 value、label、hint 组成。只允许字符串、整数、有限小数、布尔、单选和枚举多选。仅 Codex 明示 isOther 时允许自填单选值。拒绝未知校验规则、嵌套、URL 模式、凭据、跨回合与重复请求。Codex 非阻塞提问返回空答案。

```json
{"method":"answer_question","session":"<session>","task":"<task>","id":"<question>","action":"accept","values":{"scope":["docs"],"limit":["2"],"allow":["false"],"parts":["a","b"]}}
```

每个值是字符串数组，布尔值为 true 或 false 的文本。未填可选项应省略，decline、cancel 必须省略 values 或传空对象。ACP 对端收到类型化的 content，Codex 收到按问题分组的 answers。拒绝和关闭在 Codex 均返回空答案。AgentQuestion 事件仅带提问 ID，AgentQuestionResolved 只带 ID 和动作结果，客户端从 history 读取问题。看板 questions 合计 Agent 与工作流，question_run 只定位工作流。operator 及以上可回答，viewer 仅见状态信号。问题最多 16 项，表单 32 KiB，回答 16 KiB，每回合最多 32 次。提交成功仅表明 Server 收到，不保证外部进程已处理。

### 计划和工具进度（S96–S97）

`history` 的每个 Task 可含 `progress`。空进度省略。plan 为本轮最近一版步骤，最多 64 条，每项有 text、state 和可空 priority。tools 按首次出现排序，保留最近加入的 32 个工具，每项包含 id、kind、可选 name、state、started（可空）和 updated，时间为服务端 Unix 秒。more_steps 和 more_tools 表示有省略。步骤只显示至多 280 个 Unicode 字符，截断时追加省略号。

状态值为 pending、running、completed、cancelled、declined、failed、unconfirmed。缺少结果时禁止从任务结束推断工具成功。种类包括 read、exec、edit、search、fetch、mcp、agent、plan、other。客户端显示时按未知值回退。

`PlanUpdated` 事件的 text 是归一化步骤数组的 JSON，空数组清空计划。`ToolCallStarted`、`ToolCallUpdated`、`ToolCallCompleted` 的 task 非空时 text 是单个工具摘要的 JSON。按回合及工具 id 关联，完成事件可以先于开始事件到达。迁移后可能有旧的 null 占位。增量消费者按 seq 去重，终态、重新连接、失去同步或需要完整截断标记时重新读取 history。task 为空的 MCP 调用维持原有结果引用语义。


### 空闲侧聊切换 Agent

`set_side_agent { session, agent, expected_agent }` 只接受未归档、未删除、`origin='side'` 且 `parent` 非空的既有侧聊。服务端在同一个 SQLite 事务内校验 `expected_agent == sessions.agent` 并执行 `sessions::idle`（拒绝 queued/running/cancelling 任务、活动 workflow 与 pending/approved 审批），再以 CAS 更新 `sessions.agent`、删除该会话全部 `native_sessions` 并写入 `SessionUpdated`。相同 Agent 为幂等返回，不删除原生线程也不写事件。角色沿用 `can_run()`（Viewer 拒绝）。

切换前服务端在 `Execution::writes` 锁内读取当前项目 ACL，比较旧/新 Agent 的实际有效权限（read/write、Git、terminal、worktrees、agent_commands、agent_patches），拒绝任何扩大；并校验项目允许列表、无项目时规范化默认 cwd 不变、worktree checkout 对新 Agent 仍有效，存在打开终端时拒绝。`Reply::Status` 增加 `side_agent_switch` 能力位；旧 Server 缺省 false 时 Desktop 隐藏入口。

Desktop 对支持 Agent 切换的侧聊常驻显示 prompt-cache 成本说明（明确来源 Kettu 0.2.1 Release Notes、未验证 Kettu 内部实现），该提示在操作前可见、不设二次确认；旧 Server 不显示；切换通过独立 `Inspect` 请求/`Rebound` 回复分支处理，不复用会清草稿的 `Accepted`；成功保留草稿与历史、清理该子会话旧模型选择并重查新 Agent 模型，失败保留旧 Agent、草稿与旧模型。主会话仍只用 Handoff 新建会话，不提供原地切换。

prompt-cache 成本提示、一键切回与切换保留权限限制参考 Kettu 0.2.1 Release Notes 的记录行为，不是对 Kettu 内部实现的验证。Desktop 草稿、模型/推理选择和“上一 Agent”提示仅为进程内存态，不跨 Desktop 进程重启持久化；跨重启持久的是 `sessions.agent`、任务历史和同事务删除的 `native_sessions`。

## Agent 工具网关

Server 在回环监听地址上挂载 `POST /agent-mcp`（请求体上限 2 MiB），以无状态 MCP Streamable HTTP（纯 `application/json` 响应、不返回 SSE 与 `Mcp-Session-Id`）向 Agent 进程暴露工作台工具。`/agent-mcp` 只接受按任务签发的 `aster_agent_<64位小写hex>` 作用域 token，不接受 `ASTER_TOKEN` 主令牌，也不接受经 relay 转发的连接（403）。token 只在任务存活期有效，表内仅保存其 SHA-256 摘要；任务正常结束、失败、超时、取消或 panic 展开时由 RAII 守卫撤销，`schedule` 定期清理过期项。

协议实现 `initialize`（协商 `2025-11-25`/`2025-06-18`/`2025-03-26`，其它回退 `2025-11-25`）、`notifications/*`（HTTP 202 空体）、`ping`、`tools/list` 与 `tools/call`。JSON-RPC 协议级错误返回 error 对象（批处理数组 `-32600`、未知方法 `-32601`、未知工具/非法参数/跨 session 参数 `-32602`、并发超限 `-32000`）；工具业务失败返回 `isError:true` 的 MCP result。所有输出按 64 KiB UTF-8 边界截断并带 `[truncated]` 标记或 `truncated:true`。

工具与权限：`artifact_list`/`artifact_read`/`artifact_create`/`artifact_update`、`memory_list`/`memory_get`/`memory_save` 对有效作用域开放；`memory_save` 只允许 `session`/`project` 作用域，禁止 Agent 写 host 级全局记忆；`file_read` 需 `read_files`；`terminal_list`/`terminal_read` 需 `terminal`（`shell`）；`terminal_exec` 需 `terminal && agent_commands`，在 `workspace_root` 一次性执行 `sh -c`/`cmd /C`，清除 `ASTER_TOKEN`/`ASTER_RELAY_TOKEN`/`ASTER_AGENT_MCP_*`，超时杀进程组并限制输出。`[[mcp]]` 外部工具以 `mcp__<server>__<tool>` 平铺（名称规范化到 `[A-Za-z0-9_-]` 且不超过 64 字符，总工具数上限 256，发现结果缓存 60 秒）。

所有写工具与外部 MCP 调用逐次创建审批（`kind` 为 `artifact`/`memory`/`command`/`mcp`，带任务归属）并进入现有 Inbox/活动流。等待默认 50 秒；等待期间每 0.5 秒复查 token，被撤销即把 pending 审批置 `interrupted` 并返回 `isError:true`；批准后、执行副作用前再次确认 token 仍有效且任务状态仍为 `running`，否则拒绝执行。`artifact`/`memory` 完成后仅更新审批状态（不发 `FileChanged`），`command` 走 `CommandCompleted/CommandFailed`，`mcp` 保存 `tool_results` 并复核工具定义哈希。

Agent 侧接入：ACP 仅在 `initialize` 声明 `agentCapabilities.mcpCapabilities.http == true` 时在 `session/new` 与 `session/load` 注入 `mcpServers` 的 `{"type":"http","name":"aster","url":"http://127.0.0.1:<port>/agent-mcp","headers":[{"name":"Authorization","value":"Bearer <scoped>"}]}`，未声明时保持 `[]` 并发 `AgentNotice`。Pi 通过 `-e guard.js -e gateway.js` 加载扩展，`gateway.js` 在模块加载时立即读取并删除 `ASTER_AGENT_MCP_URL`/`ASTER_AGENT_MCP_TOKEN` 环境变量，注册 `mcp__aster__<tool>` 工具；`guard.js` 对 `mcp__aster__` 前缀直接放行（由 Server 侧审批）；运行时在 `--tools` 始终追加 `mcp__aster__*`（无内置工具时传 `--tools mcp__aster__*` 而非 `--no-tools`），token 只经子进程环境变量传递，不进入 argv。
