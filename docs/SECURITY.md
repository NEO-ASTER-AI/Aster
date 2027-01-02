# 部署安全边界

服务以受信任的独立用户运行。令牌使用至少 32 个 ASCII 字符的随机值。独立 Server 将其保存在权限受限的环境文件中；Desktop 自管主机在用户数据目录生成凭据，Unix 上目录为 0700、令牌文件为 0600，不写入偏好或传给 Agent。配置、数据库和证书目录也需隔离。`/v1/call` 使用主令牌、设备令牌或 Relay 证书；`/v1/pair` 使用一次性邀请，`/v1/hook` 使用独立 Webhook Bearer，`/v1/shared` 使用分享密钥及可选口令，`/healthz` 仅返回 ok。Relay 证书模式还要求主令牌。直接访问 API 的主令牌具有 admin 权限，允许管理会话、审批、设备、技能/自动化和分享。终端用户凭据、会话内容和审批详情属于敏感数据，SQLite 文件当前以明文保存。

Agent 在指定目录运行，提示通过标准输入传递。CLI 和 ACP 都会继承服务账号的大部分环境和权限，只额外移除 ASTER_TOKEN 与 ASTER_RELAY_TOKEN；其它服务环境变量中的云凭据、代理或数据库口令仍可能被子进程继承，不应放在 Agent 的执行环境中。MCP stdio 与 SSH 使用清空环境后的白名单，规则不同。ACP 文件回调和 Desktop 文件编辑必须经过 Aster 的原内容校验与单次审批，但这只约束 Aster 文件接口，未强制拦截 Agent 子进程在操作系统层的直接写入。因此只能登记信任的本机程序。限制可访问的目录和服务账号权限。中继必须隔离两套信任根，设备撤销范围见 DEVICE_PAIRING.md。

resources/licenses 收录 CPUI 和 Cargo.lock 对应依赖的许可证声明与可找到的根目录通知。部分 crate 的打包归档缺少根目录许可文件，完整列表在 THIRD-PARTY.txt。正式发布仍需复核上游权利声明、平台依赖和分发义务。

工作区权限按 Agent 名静态定义。文件访问由 cap-std 目录句柄约束，业务 API 拒绝绝对路径和父目录分量；ACP 只把工作区内的绝对路径转换为相对路径。写入需独立 write_files 权限，并保存审批决定与执行结果。配对短码只存哈希，证书账本按 SHA-256 指纹在握手和会话期间生效。仅在受信任的仓库启用 Git，命令由固定参数构建，禁用外部 Diff 和文本转换。Git 推送仅使用已批准快照中的 HEAD、当前分支、upstream 和推送 URL 摘要，固定参数禁止强制更新、标签跟随、镜像、钩子和子模块递归，并限制协议白名单；审批复核到执行之间远程配置或仓库状态仍可能变化。终端以服务账号运行，可访问该账号拥有权限的任意资源，工作目录只决定起点。启用后仅 admin 和 maintainer 可以输入命令。命令输出和回显可能进入持久事件表。项目级文件、Git 与终端能力覆盖已接入；按设备进一步划分的项目 ACL 与数据留存策略仍待实现。常见凭据识别已覆盖记忆、提问和进度，但不能识别所有机密；审计已记录设备、角色、扩展和分享等事件，外部审计导出及保留策略仍待实现。

UPSTREAM.txt 补录 53 项依赖的上游声明、作者文件或许可说明。除两个 winapi 导入包按与归档一致的原始清单定位发布提交外，按各包 .cargo_vcs_info.json 的 SHA 定位。dispatch 0.2.0 仅找到清单作者和 MIT 标识。Apple SDK 衍生绑定、平台运行时和完整第三方声明仍待发布前复核。

### Agent 工具网关安全边界

Server 在本机回环监听地址挂载 `POST /agent-mcp`，只接受按任务签发的 `aster_agent_` 前缀短期作用域令牌，**不接受 `ASTER_TOKEN` 主令牌**，也不接受经 Relay 转发的调用（403）。令牌只在内存表中保存 SHA-256 摘要并随任务 RAII 守卫注销：任务完成、失败、超时、取消或 panic 时立即失效；真实 Pi 网关 E2E 已验证任务完成后旧令牌请求返回 401。

网关工具按配置范围、`[access]` 权限与项目 ACL 裁剪。显式配置了 `[access.<agent>]` 时（`ASTER_PI_ACL_ENFORCED=1`），会话权限模式只在有效 ACL 内调整工具审批策略，不扩大工具、路径或命令上限；未配置 `[access]` 的 Agent 在桌面默认形态下启用 Kettu 式运行时权限门（`ASTER_PI_ACL_ENFORCED=0`，详见下文）：显式选择「完全访问」（`full-access`）时，Pi 本地工具门在工作区路径边界与 `allowRead`/`allowWrite`/`allowCommands` 上限内免逐次确认，网关写工具与外部 MCP 调用也跳过交互审批（不创建审批记录），但仍校验 ACL、令牌有效且任务为 `running` 以及工具输入；「计划」（`plan`）从 `--tools` 与网关目录移除本地 `edit`/`write`/`bash`、网关写工具和外部 MCP，并在工具钩子与服务端两层拒绝写调用，只保留只读工具。未显式携带 `permission_mode` 的旧客户端、工作流与 Bot 调用，以及显式「默认」「接受编辑」「自动」模式的网关写操作，仍在执行前创建与任务绑定的 Aster 审批，最长等待 50 秒；超时、拒绝或任务离开 `running` 状态均不执行副作用，且在执行副作用前再次校验令牌有效与任务仍在运行。Pi 侧的 `guard.js` 与 `gateway.js` 属于进程内工具钩子：它们配合 `--no-extensions --no-mcp` 与按权限生成的 `--tools` 白名单收敛官方内置工具和 MCP 入口，但不是操作系统级沙箱；拥有完全访问或未限制 shell 的程序仍须以受信任服务账号运行。

### 审批与文件目录

ACP 只在目标文件名确实不存在时准备创建。链接、无权读取、无效文本、目录和文件过大均不得走新建流程。Aster 文件接口逐层检查目录并拒绝符号链接。提交前从项目根重新打开父目录，Unix 比较设备号及 inode，其他系统比较创建时间。后者的识别能力较弱。新文件通过同目录临时文件和排他硬链接发布，文件系统不支持硬链接时操作失败。现有文件再次比对原文，外部进程仍可能在比对与替换之间改动。请隔离不受信任的进程。

### Codex 外部审批

`agent_commands` 和 `agent_patches` 分别控制是否允许将 Codex 的单次命令或补丁请求交给用户批准，默认均关闭。后者同时要求 write_files。启用后 reviewer、maintainer、admin 可通过已有 Decide 接口审阅，operator 和 viewer 看不到审批详情，无法批准。只将可信主机与审批人放在同一权限域。

- 命令要求完整命令字符串和项目根工作目录。对网络授权、附加权限、其他环境和跨回合请求直接拒绝。批准的命令可能在只读沙箱外运行，应逐字核对。
- 补丁只接受已收到变更内容的活动项，最多 16 个目标、128 KiB 审批文本。拒绝目录授权、移动、越界和链接目标，审核前后检查父目录与现有文本。审批后由外部程序应用补丁，Aster 无法强制保证它最终只修改所列内容。直接文件接口的原子发布保证不适用于外部程序。
- 只返回一次 accept 或 decline。其他权限请求不授予任何范围。已授权的服务账号、供应商设置、只读命令、第三方工具仍需由部署者限制。


### Pi RPC 与内置 guard 扩展

Pi 以 `--mode rpc` 每任务一个长驻子进程运行，跨任务恢复依赖 Pi 原生 `.jsonl` session 文件（位于运行账号的 Pi session 目录，含对话原文，须与数据库同等保护）。运行时为 Pi 固定追加 `--no-extensions --no-mcp`，防止加载用户/项目第三方扩展或内置 MCP 绕过工具白名单；仅通过 `-e` 显式加载内嵌的 Aster `guard.js`（写入 0700 临时目录，随子进程生命周期清理）。用户配置 `args` 不能自行指定 `--tools`/`--no-tools`、session 参数或额外扩展。

- **显式配置 `[access.<agent>]`（`ASTER_PI_ACL_ENFORCED=1`）**：内置工具暴露由有效 ACL 决定：`read_files` 控制只读工具，`edit`/`write` 需 `write_files` 与 `agent_patches`，`bash` 需 `agent_commands`。`guard.js` 在 `tool_call` 内再次校验 `ctx.hasUI`、允许名单与工作区词法路径边界，拒绝未知工具。
- **未配置 `[access]`（`ASTER_PI_ACL_ENFORCED=0`，对齐 Kettu）**：`--tools` 声明全部内置工具 `read,grep,find,ls,edit,write,bash`（外加网关 `mcp__aster__*` 模式），不再按权限模式或 ACL 静态删工具；`guard.js` 在 `tool_call` 按五档权限模式做放行（返回空）/审批（`ctx.ui.confirm` → `db.approve`）/拒绝（`block`）：
  - `full-access` 直接放行全部本地工具（不弹交互审批，不卡工作区词法边界；网关工具仍由服务端网关校验令牌、任务状态与 ACL）。
  - 非敏感读取：`auto`/`plan` 任意路径放行，`default`/`accept-edits` 工作区内放行、工作区外弹审批；敏感读取（`.ssh`/`.env`/私钥/`credentials` 等）在非 `full-access` 档位均弹审批。
  - 编辑/写入：`accept-edits`/`auto` 对工作区内非敏感路径直接放行，`default` 弹审批；敏感路径或工作区外写入一律弹审批。
  - `bash`：`auto` 对 `safeCommand` 白名单（`pwd`/`ls`/`dir`/只读 `git status|diff|log` 且无 shell 组合字符）直接放行，其余弹审批；`default`/`accept-edits` 均弹审批。
  - `plan`：非敏感读取放行（敏感读取弹审批），编辑/写入/bash 直接拒绝并提示只读模式。
  - 其他未知/扩展工具弹审批而非直接硬拒（`aclEnforced` 模式下仍拒绝）。
  审批仍走 Aster `db.approve`（需要 `can_review` 角色在 Composer/收件箱批准，超时/拒绝不执行），与 Kettu 单机 `confirm` 回调相比保留了 Aster 的多设备角色审批边界。无项目新会话的默认 cwd 由 `Execution::session_cwd` 分配为数据库同级的 `scratch/scratch-<id前12位>` 独立目录（已存在或已有其它历史任务的老会话保留原默认根，避免破坏已有原生 session 文件 cwd 校验）；原生 session 已绑定时直接采用 session 文件头记录的 cwd。
- `edit`/`write` 和 `bash` 执行前通过 `ctx.ui.confirm`（不带 timeout 字段）经 RPC `extension_ui_request` 桥接为 Aster 标准 `db.approve` 审批，Desktop/收件箱以 `Call::Decide` 决定。Agent 侧 select/input/editor 请求同样经过凭据特征校验后走结构化提问；带 timeout 字段、并发第二个对话框或非法/超限表单立即回 `cancelled:true` 不挂起。任务取消或超时会先取消待答对话框、清队列并发送 `abort`，超时强杀进程组。

边界必须明确：`guard.js` 是 Pi 进程内的钩子，**不是操作系统沙箱**。词法路径检查不解析符号链接；被批准的 `bash` 以运行服务账号的全部权限和网络能力执行；被批准的 Pi 原生 `edit`/`write` 由 Pi 直接写盘，不经过 Aster `agent_write_text`，因此不产生 Aster 的原子替换或 `file_changes` 快照记录。需要强隔离时应在容器、独立低权限用户或只读挂载中运行。`Task.output` 与 `MessageDelta` 只保存最终可见助手回复（Pi 工具调用轮的中间说明文字进入 `Progress.items` 的 `text` 条目）。思考流（Pi `thinking_*` 与 ACP `agent_thought_chunk`，统一为 `ThinkingDelta`）和工具详情（`ToolCallStarted/Updated/Completed`）按顺序聚合进 `task_progress` 快照的 `Progress.items` 时间线，随 `Task.progress` 下发并在重启、备份与分叉后保留；工具事件在 `events` 表中写归一化紧凑通知 JSON，思考事件写 `{"delta":...}`。compaction 摘要原文与原始供应商报错文本仍不写入 Aster 事件。

### GitHub 仓库拉取与自动登记

`Call::Repo`（`RepoAction`）仅 `Admin` 可调用，`clone_start` 还要求主机开启 `allow_project_registration`（本机桌面已开启）。URL 严格限制在 GitHub 域名与两段 `owner/repo` 字符白名单，拒绝 `file://`、`ext::`、参数注入、内嵌账号密码或子路径；克隆通过 `git clone -- <URL> <目标>` 参数数组执行（不经 shell），禁用交互式凭据提示，令牌不会写入 URL、命令行参数或进程环境。本地父目录必须已存在，目标子目录必须不存在或为空（绝不覆盖已有非空目录）；失败/取消/超时仅在目标目录由本次新建时清理残留目录。`gh` 搜索走主机已登录的 `gh` CLI，错误文本脱敏 token 特征。拉取目录创建在目标主机本地文件系统上；拉取完成后客户端再按现有 `RegisterProject` 权限与路径校验登记项目。

### Agent 提问的边界

表单内容来自运行中的外部程序。只填写愿意交给该程序和模型的信息。字段名、标签、提示、表单和输入会检查常见凭据特征，不能识别一切机密。拒绝 isSecret、URL 模式和未知格式。提问本身不能批准命令、授权账户或改写文件。决定须经对应审批。Server 不持久化答案原文，但上游 Agent、模型供应商和后续普通回复仍可能记录它。

### 进度数据

工具 ID 按任务和外部 ID 计算摘要用于关联，不提供保密性。**按当前产品决策（方案 B），`Progress.items` 时间线全局保留思考文本、中间助手说明、工具名称、工具入参（如 bash 命令、文件路径）和工具结果/部分输出文本，并随会话快照下发给所有具有会话读取权限的角色（包括 Viewer 远程设备）**，不再对这些字段做凭据脱敏。仅过滤控制字符与双向覆盖字符，且做单轮容量有界截断（最多 200 个条目、合计约 512 KiB；单条思考 64 KiB、单工具入参 16 KiB、输出 32 KiB），超出后设置 `more_items` 并不再追加新条目；完整未截断原文仍保存在各 Agent 自身的会话文件中。`Progress.plan` 计划文本仍按凭据特征检查替换为 `[redacted]`。计划与工具/思考时间线均可被具有会话读取权限的设备看到——不要在共享或低权限设备可访问的会话中运行会输出密钥的命令。审批、终端、用户正文和正式回复具有各自的可见范围。永久擦除会话记录须用 `purge(session)`（`Call::Purge`，仅 `Admin` 角色，UI 菜单仅对管理员显示且需二次确认不可恢复）：物理删除会话子树及关联任务/事件/审批/产物/运行等数据库行，并写审计与游标唤醒事件。它不会删除项目文件或外部 Agent 自己目录中的原生 session `.jsonl` 文件，也不能抹掉在删除前已经生成或导出的历史备份/快照——若目的是消除机密泄露，仍需轮换机密并处理这些外部文件与旧备份。迁移不安全擦除旧库、备份和日志，请按原保密等级保管。


侧聊切换 Agent 由服务端在 `Execution::writes` 临界区内按当前项目 ACL 比较实际有效权限，拒绝任何权限扩大（含 read/write、Git、terminal、worktree、`agent_commands`、`agent_patches`），并拒绝项目不允许、默认 cwd 改变、worktree 预检失败或存在打开终端的切换。Desktop 对支持 Agent 切换的侧聊常驻展示 prompt-cache 成本说明（来源 Kettu 0.2.1 Release Notes，未验证内部实现；提示在操作前可见、不设二次确认；旧 Server 不显示），禁用只是体验保护，事务内 `sessions::idle` + `expected_agent` CAS 才是权威。
