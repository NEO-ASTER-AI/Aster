# 执行边界

```mermaid
flowchart LR
    subgraph DesktopProcess[Desktop 进程]
        UI[CPUI Desktop]
        Managed[ManagedHost]
        Embedded[aster-server::Service]
        UI -->|本机回环 HTTP| Embedded
        Managed -->|启动与关停| Embedded
    end

    subgraph Headless[独立 Server 进程]
        Daemon[systemd 或 Docker]
        Standalone[aster-server::Service]
        Daemon -->|长期运行| Standalone
    end

    Mobile[Android / iOS / HarmonyOS]
    Relay[可选 Relay]
    Remote[外部 Aster Server]

    UI -->|显式 ASTER_URL：HTTPS 或 SSH| Remote
    Mobile -->|HTTPS 或 Relay| Embedded
    Mobile -->|HTTPS 或 Relay| Standalone
    Mobile --> Relay
    Relay --> Embedded
    Relay --> Standalone

    Embedded -->|同一核心实现| Core[路由、认证、调度]
    Standalone -->|同一核心实现| Core
    Embedded --> LocalDB[(Desktop SQLite)]
    Standalone --> ServerDB[(Server SQLite)]
    Embedded --> Agents[受配置的 Agent / 工作区]
    Standalone --> Agents
```

Desktop 退出会停止左侧内嵌实例，移动端不能再控制它；独立 Server 由系统服务继续运行。两个实例只共享 `Service` 代码、协议和数据库格式，不共享内存状态或 SQLite 文件。Relay 只转发端到端加密流，不替代设备授权。

aster-protocol 包含 Serde 模型以及无 I/O 的权限、表单和进度校验。aster-host 实现统一的本机回环、HTTPS、OpenSSH 和客户端证书访问，Desktop 只使用该接口。aster-server 库装配路由、认证和任务调度：独立 `aster-server` 二进制与 Desktop 的内嵌主机共用同一 `Service`，不存在第二套本机运行时。aster-runtime 负责进程和协议适配，aster-storage 负责会话、队列和事件事务。Relay 独立部署，仅转发端到端加密流。

Desktop 在没有显式 `ASTER_URL`、`ASTER_TOKEN`、`ASTER_CA`、`ASTER_IDENTITY` 时自行生成配置和主凭据，并持有内嵌 `Service` 的关停通道。`ASTER_DATA_DIR` 可覆盖其数据目录。完整退出 Desktop 会停止该实例，移动端随即无法访问；独立 Server 不依赖 Desktop，仍可由系统服务长期运行。移动客户端只连接远端主机，Windows Desktop、Linux Desktop 和 headless Server 使用同一请求、存储与设备授权模型。

首次生成的 `host.toml` 只含回环地址、数据库、并行度和 Agent 发现，不含 `[access.*]` 或 `[[relay]]`。因此默认不开放界面工作区文件/Git/终端面板或 Relay；需要这些面板能力时，应显式配置并重启 Desktop。Agent 会话方面，桌面内嵌主机对未配置 `[access]` 的 Agent 采用 Kettu 式运行时权限门（内置工具默认声明给模型，按权限模式放行或审批），无项目新会话默认在数据目录 `scratch/` 下使用独立子目录。

API 提交只负责持久化。调度器按容量领取任务，同一会话串行、跨会话并行。客户端关闭只释放自己的请求。Server 启动时先独占数据库，恢复排队任务，对正在执行的外部进程标记 interrupted，保留已有输出和事件供人工判断。进程退出不保证其外部副作用可回滚。

aster-execution 由 Server 组装。按 session 验证归属后查询 access，文件和 PTY 控制运行在阻塞线程池，Git 使用 Tokio Process。PTY 从打开到退出由独立读线程和 Server 注册表持有，事件进入 SQLite。本机与远程 Host 共用同一 `Call` / `Reply` 请求模型。

工作流图校验在 aster-workflow。调度进度、用户决定和节点快照由 aster-storage 持久化。aster-artifact 校验内容与访问口令，aster-mcp 连接管理员指定的 stdio 或 Streamable HTTP 工具，apps/server/src/extensions.rs 处理目录和调用审批。aster-update 是独立的维护工具。它不链接 Desktop 或 Agent Runtime。

### 独立的 Agent 调度

Server 统一负责调度，无需在线客户端。Store.claim 在选取任务时同时检查会话顺序、会话暂停、Agent 启用、取消收尾及并发上限。没有符合条件的任务时等待数据库的变更通知。CPUI 和原生端通过 status 取得快照，使用 control_agent 修改策略。各端仅持有最近一次确认的版本和任务清单。Relay 的数据流与队列生命周期分离。
