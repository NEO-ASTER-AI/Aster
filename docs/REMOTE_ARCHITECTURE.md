# 远程架构

Local 与 Remote 复用同一 HostRuntime 请求。Desktop 默认在本进程内启动 `aster-server::Service`，再经本机回环连接它；不另装常驻服务。显式设置 `ASTER_URL`、`ASTER_TOKEN`、`ASTER_CA`、`ASTER_IDENTITY` 任一变量时，Desktop 不启动内嵌主机，只连接外部 Server。移动端只接远端，但 Windows Desktop、Linux Desktop 和独立 Linux Server 对移动端都是同一类 Aster 主机。

Desktop 的内嵌主机随整个应用生命周期运行，完整退出后停止并拒绝后续移动端控制；没有退出后后台常驻或登录自启语义。独立 Server 继续由 systemd、Docker 等保持在线。当前前台恢复时刷新历史与审批状态，事件游标仅保存在当前连接的后台线程中，重启或重建连接后不承诺从持久化游标续传。多主机离线缓存与重启后恢复游标仍需验证。业务 API 以各主机的 Server 数据库为权威。跨网络需 HTTPS 或经完整认证的端到端通道。Relay 出站隧道断开后，正在运行的 Server 调度器仍由自身生命周期管理；Desktop 退出时，其 Relay 也随内嵌 Service 停止。每台设备各自追赶历史。

## 通过 OpenSSH 连接

桌面连接页填写 `ssh://dev:8787` 并输入该 Server 的独立设备令牌。也可将 ASTER_URL 设为此地址。dev 对应本机已有的可信 OpenSSH 主机别名，8787 是远端回环地址上的 Aster Server 端口，省略时使用 8787。SSH 登录用户名、登录端口、密钥和跳板由本机 OpenSSH 配置决定。使用非默认配置时将 ASTER_SSH_CONFIG 指向客户端受保护的配置文件。连接前先独立核对主机指纹，确保已写入 known_hosts 且非交互认证可用。不要从不可信来源导入 SSH 配置，其中的代理及匹配命令可在本机执行。

Desktop 通过 OpenSSH 的标准输入输出通道访问远端 127.0.0.1 的指定端口。本机没有额外监听端口。只接受简单 ASCII 主机别名或 IPv4 地址，用户名和连接选项不能写入 URL。禁用主机密钥自动信任、交互提示、Agent 转发、LocalCommand 和连接复用套接字。每条 HTTP 连接持有独立子进程，空闲连接由 Hyper 池管理。SSH 连接故障后通过新连接追赶 Server 事件，写操作失败时先核对状态。不会自动在远端安装或停止 Server。移动端邀请仍只使用 HTTPS。建议服务器侧专用 SSH 账号只允许访问指定的回环端口。
