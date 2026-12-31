# 信任模型

初期部署为单管理员。Server 绑定回环地址，配置文件和 Agent 程序由管理员控制。直连主令牌具有 admin 权限。设备角色独立校验。传输层允许回环 HTTP、可信 HTTPS 或通过 OpenSSH 访问远端回环。SSH 连接依赖本机可信的配置与主机密钥，仍使用 Server 令牌独立鉴权。提示作为 stdin 数据，程序和参数只由部署配置决定。子进程仍拥有服务账号的系统权限，生产部署需独立账号、隔离工作目录和工具审批。

Desktop 自管主机在当前用户数据目录生成配置和主令牌；Unix 上主机目录为 0700、令牌文件为 0600，令牌不进入 Desktop 偏好，也不通过环境变量传给 Agent。Desktop 仍只监听回环地址，退出后内嵌实例下线。独立 Server 继续使用部署环境提供的主令牌和系统服务生命周期。

设备权限按主机共享。外层 TLS 在 Relay 终止，只保护 Host 与 Relay 的逐跳链路；内层 TLS 由设备及 Server 端到端终止。Relay 可见路由标识、地址、帧大小和时序，禁用票据与早期数据，轮换凭据时撤销旧连接。

|角色|允许的操作|
|---|---|
|viewer|共享主机上的会话和消息、已启用的文件及 Git 读取，隐藏终端事件和审批详情|
|operator|增加提交、管理会话及请求写入|
|reviewer|增加查看审批详情、允许和拒绝，以及 MCP 工具审批与工作流保存/删除|
|maintainer|增加可选终端，等价于信任其使用服务账户|
|admin|增加设备与审计、技能/自动化/MCP 配置、产物分享发布/查询/撤销，只走主令牌|

这里的 admin 直连指请求没有 Relay Transport 扩展，包括回环或经 OpenSSH 转发到 Server 回环监听的连接；不是任何 HTTPS 或 SSH 形式的远程地址都能获得 admin。Relay 证书模式按证书角色授权，独立令牌 Relay 路径拒绝主令牌。

按请求校验访问范围，设计参照 [OWASP Authorization Cheat Sheet](https://cheatsheetseries.owasp.org/cheatsheets/Authorization_Cheat_Sheet.html)。角色不隔离用户会话，受托 Agent 输出仍可能包含敏感信息。部署多个互不信任的团队时需使用独立 Server 账号和数据目录。

## 产物发布

分享使用独立 256 位随机密钥，数据库只保存 SHA-256 摘要。可选密码经 [ring PBKDF2](https://docs.rs/ring/latest/ring/pbkdf2/index.html) 使用随机分享 UUID 为盐、HMAC-SHA256 和 600,000 次迭代计算。参数参考 [OWASP Password Storage Cheat Sheet](https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html)。运算在数据库互斥锁外执行，并发上限为 2。该上限不能替代反向代理的连接限流。访问密钥和密码不进 URL、审计事件或通知。响应类型为 JSON，禁止缓存和内容嗅探，隐藏会话和批注。撤销无法收回接收者已下载的文本。

MCP 目标由 Server 配置。远端调用共享该配置的工具凭据，角色授权仍由 Aster 处理。工具描述和结果是不可信文本。新协议中标注的参数可能成为 HTTP 头，批准前必须核对。不要把凭据放在工具目录或消息参数中。独立文件只隔离配置下发，无法约束同一系统账号下已获授权的外部进程。部署时按[扩展说明](EXTENSIONS.md)控制文件权限与网络出口。

## Agent 控制面

仅 admin 和 maintainer 可修改此主机已配置的 Agent。Server 校验名称、版本、并发范围和中断清单。接口不接受环境变量、可执行路径、命令或模型凭据。取消会关闭任务的待审批入口，过期回调不能再申请写入。已获批并已经开始提交的外部操作可能生效，停止进程不具备文件回滚能力。
