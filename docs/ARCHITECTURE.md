# 执行边界

aster-protocol 只含 Serde 模型。aster-host 实现统一的本机回环及 HTTPS 访问，Desktop 只使用该接口。aster-server 库装配路由、认证和任务调度：独立 `aster-server` 二进制与 Desktop 的内嵌主机共用同一 `Service`，不存在第二套本机运行时。aster-runtime 负责进程和协议适配，aster-storage 负责会话、队列和事件事务。Relay 独立部署，仅转发端到端加密流。

Desktop 在没有显式 `ASTER_URL` 等客户端环境变量时自行生成配置和主凭据，并持有内嵌 `Service` 的关停通道。完整退出 Desktop 会停止该实例，移动端随即无法访问；独立 Server 不依赖 Desktop，仍可由系统服务长期运行。移动客户端只连接远端主机，Windows Desktop、Linux Desktop 和 headless Server 使用同一请求、存储与设备授权模型。

API 提交只负责持久化。调度器按容量领取任务，同一会话串行、跨会话并行。客户端关闭只释放自己的请求。Server 启动时先独占数据库，恢复排队任务，对正在执行的外部进程标记 interrupted，保留已有输出和事件供人工判断。进程退出不保证其外部副作用可回滚。

aster-execution 由 Server 组装。按 session 验证归属后查询 access，文件和 PTY 控制运行在阻塞线程池，Git 使用 Tokio Process。PTY 从打开到退出由独立读线程和 Server 注册表持有，事件进入 SQLite。RemoteHost 与 LocalHost 共用同一请求模型。

工作流图校验在 aster-workflow。调度进度、用户决定和节点快照由 aster-storage 持久化。aster-artifact 校验内容与访问口令，aster-mcp 连接管理员指定的 stdio 或 Streamable HTTP 工具，apps/server/src/extensions.rs 处理目录和调用审批。aster-update 是独立的维护工具。它不链接 Desktop 或 Agent Runtime。

### 独立的 Agent 调度

Server 统一负责调度，无需在线客户端。Store.claim 在选取任务时同时检查会话顺序、会话暂停、Agent 启用、取消收尾及并发上限。没有符合条件的任务时等待数据库的变更通知。CPUI 和原生端通过 status 取得快照，使用 control_agent 修改策略。各端仅持有最近一次确认的版本和任务清单。Relay 的数据流与队列生命周期分离。
