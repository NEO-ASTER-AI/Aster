# 数据与恢复

SQLite user_version 版本化迁移。sessions 持有 UUID、标题和代理，tasks 按递增序号排队，唯一请求 ID 防止重复提交，提示词与回复关联在任务上。events 以全局自增序号保存会话和任务事件。外键、事务和按会话索引保证一致性。Desktop 只缓存投影。

user_version=2 新增 approvals 和 devices。approvals 保存会话、可选任务、文件修改前后内容、单次决定与 pending/approved/rejected/completed/failed/interrupted 状态；重启会中断未执行写入。devices 保存名称、证书 SHA-256 指纹、状态、配对码哈希、失败次数和过期时间，不保存设备私钥或明文短码。

当前主要表覆盖 sessions、tasks、events、approvals、devices、native_sessions、workflows、artifacts、memories、agent_controls、project_roots 等。设备与设备凭据按主机隔离。项目没有单独的 hosts/workspaces 表：Server 配置中的项目通过 `project_roots` 将项目 ID 绑定到规范化目录，标题与可用 Agent 由配置返回；会话使用 `project` 外键引用项目 ID。通过 [Server CLI](SERVER_DAEMON.md) 在线备份，恢复到独立目录，校验 integrity_check、foreign_key_check 和版本，核对任务后再启动。

v3 增加角色、凭据类型、短期 invitations 和 audit，设备令牌只存指纹。权限变更通知在事务提交后发送。审计保存主体、动作、目标和时间，包含配对、授权、角色调整、轮换、撤销、审批尝试和权限拒绝。审计 API 返回最近 200 项。

v4 为 sessions 增加分支、暂停和回收站标记，tasks 增加排队优先级，usage 按实际任务 ID 记账，read_cursors 按认证主体隔离。native_sessions 记录程序、目录及参数对应的配置摘要、供应商会话和最后的任务 ID，领取时移除，成功后写回。Fork 不复制凭据、外部会话 ID 或计费记录。

## 版本 5

workflows 按修订号更新。workflow_runs 保留独立定义快照和节点指针。每一步在事务与保存点内同时写入 workflow_steps、子会话、审批或产物和事件。暂停只阻止下一步。审批和问题等待可跨重启保留。子任务沿用现有恢复约定，服务异常中断时原进程不会重放。已删除模板仍可查询已冻结的运行。每会话最多 16 个活跃运行，每个定义限制 64 个可达的无环节点。

artifacts 维护 head，artifact_versions 按 (artifact,version) 追加。comments 和 shares 外键均指向具体版本。单份正文最多 1 MiB。HTML 视为不可信源文本，CSV 以规则行解析，幻灯片以独立的 `---` 行分隔，画布存 0 至 1 的归一化矩形。

## 版本 6

skills 存储管理员确定的指令版本，routines 保存周期、下次到期时间与可撤销的 Webhook 摘要。routine_runs 使用任务定义和请求编号作为去重键。tool_results 以审批编号关联持久化结果。见 [扩展说明](EXTENSIONS.md)。

## SQLite v7 · 附件与记忆

attachment_blobs 以内容摘要去重。task_files 绑定任务、零基位置、文件名和摘要。memories 维护作用域、所有者和当前版本，memory_versions 记录每次正文、标题、删除标记及时间，task_memories 以复合外键固定发送时的版本。同一次提交同时写入任务、关联和事件。分支复制已完成任务的引用，原会话级记忆不会变成新会话可选的记忆。删除是可撤销的软删除，旧任务、快照和供应商上下文可能仍包含原文。

快照检查接受 v6 至当前 v22。v7 校验附加表和所有文件摘要；v13 额外检查项目根和会话项目字段，v14 检查会话 `checkout` 字段。v6 的副本在首次启动时事务迁移。回退到仅支持旧版本的程序应配合升级前快照，不能直接打开新库。

## SQLite v8 · 看板与收件箱

sessions.pinned_seq 使用置顶事件的序号，不依赖客户端时钟。notice_overrides 以认证主体和通知序号为主键，保留与批量游标不同的逐条选择。两个使用同一主体的窗口共享阅读状态，独立授权设备隔离。comments.notice_seq 关联新增评论与事件，旧数据不猜测版本。usage_by_time 索引支持按日统计，输入已含缓存，不再相加。回退到仅识别 v7 的程序需要升级前快照。

## SQLite v9 · Agent 调度

`agent_controls` 以配置名称为键，保存 enabled、可空的 concurrency 和单调递增的 revision。未出现过的配置默认启用、继承 parallel、版本为 0。重新使用同名配置会继承这些值。调度与控制都在 Server 的 SQLite 事务里检查，客户端不能写库。工作槽总数降低后按实际容量限制并发，已运行任务不会因下调上限被取消。

全局事件在 events 中用 NULL session 表达，只允许无 task 的 AgentControlChanged。迁移时保留原序号、AUTOINCREMENT 上界、comments.notice_seq、notice_overrides 和读游标，重建索引并校验外键。版本 9 快照检查新增表，恢复时沿用暂停和并发策略。

## SQLite v10 · 回合补充

只有正在运行且对端已声明扩展的任务可以开启 tasks.steerable。steering 以请求 UUID 去重，seq 表示发送顺序，task 外键指向指定回合。每个任务最多一条 sending。终态触发器关闭入口，将 pending 标为 unsent，将 sending 标为 unknown。恢复备份和 Server 重启也走这条路径。搜索保留全部补充内容，复制已完成的历史及重新构造上下文时只采用 injected。

## SQLite v11 · 回合提问

task_questions 保存结构化问题和处理状态。部分唯一索引保证每回合最多一个 pending。当任务退出 running，触发器将未决请求标为 interrupted。响应通过单连接内存 TEMP 表交接，领取、取消或断电会清除正文。设备并发提交时，只有首个匹配会话、回合、问题 ID 且通过验证的回答成功。审计只写动作和标识。已回答的正文不加入历史、备份或新分支。Agent 若在后续输出中自行引用正文，则按正常消息存储。

## SQLite v12 · 回合进度

task_progress.task 指向 tasks.id，每个回合一条 JSON 快照。写入进度和事件同事务提交。会话历史一次联查，已结束或重启中断的回合读取时将未完步骤和工具标为 unconfirmed。Fork、侧聊与交接复制已完成的任务快照，不触发工具。外部执行结果必须另行确认。

从 v11 升级时按 seq 每批读 16 条旧活动事件，原位更新展示字段。保留 seq、created、通知引用、游标及不含 task 的独立 MCP 结果引用。无法解析的旧载荷用 JSON null 占位，已有 v11 备份和旧磁盘页仍可能含敏感数据。快照检查会逐条解析 v12 数据。

## SQLite v13 · 具名项目

`project_roots` 保存项目 ID 与规范化工作根。`sessions.project` 引用该 ID，并建立按项目检索的索引。项目标题和允许使用的 Agent 仍来自 Server 配置，未登记项目不会凭客户端输入创建。创建会话时省略项目 ID 则使用 Agent 默认目录。分支、交接、工作流节点及项目记忆继承原项目范围。

## SQLite v14 · 会话工作树绑定

`sessions.checkout` 以 JSON 保存工作树名称、路径、原仓库、Git 目录及身份摘要，并校验 JSON 合法性。它不是另一套会话存储。`sessions_checkout` 是仅覆盖未归档且未删除会话的部分索引，用于防止多个活动会话占用同一工作树。`create_in_worktree` 只接受服务端重新列出的有效选项，写入时再次校验选择。后续文件、Git 和终端操作通过该记录重新计算工作根，归档、恢复及分支沿用对应约束。

## SQLite v15–v20 · 桌面工作台

v15 为任务增加可排序的 Rewind/Redo 状态；v16 固定每轮的模型与推理强度选择。v17 增加 Desktop 登记项目及其标题和 Agent 列表，项目目录仍由 `project_roots` 统一约束。v18 保存经审批文件变更的前后快照，供按会话或回合审查和恢复；v19 保存项目级文件、Git 与终端能力覆盖。v20 为技能标记 Server 预置或本机导入来源。上述迁移均保持事务升级；v22 为 tasks 增加任务级 agent 归属并回填既有任务，submit 与 link 复制保留该归属，usage 按任务归属分组，当前快照与备份校验上限为 v22。

## SQLite v22 · 任务级 Agent 归属与侧聊重绑定

`tasks.agent` 记录每个回合实际执行的 Agent。v22 迁移按所属会话回填旧任务；新任务在提交事务内写入当前会话 Agent，Fork、侧聊和交接复制保留源任务归属。侧聊 `SetSideAgent` 只更新 `sessions.agent` 并在同一事务删除该会话的 `native_sessions`，不修改历史任务、`task_turn_options`、附件、记忆或父/子关系；旧轮次 usage 仍归旧 Agent。

## SQLite v21 · 持久化稍后处理

`notice_snoozes` 以 `(actor,seq)` 保存按认证主体隔离的 UTC 到期秒数及创建时间，外键引用事件并级联删除。它独立于 `notice_overrides` 和 `read_cursors`：标记已读、撤销已读和批量已读不会清除 Later。主 Inbox 在 `LIMIT 100` 前排除未到期项；LaterList 单独按到期顺序返回。到期只通过读投影自动恢复，不新增事件，保留原有 seen、waiting、reference 和版本语义。
