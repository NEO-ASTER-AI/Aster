# 独立 Server 部署

本章只适用于需要独立、长期在线的 headless Server；普通 Desktop 单包使用不需要执行这里的安装步骤。

构建 cargo build --release --locked -p aster-server -p aster-relay-server。Server 读取命令行第一个 TOML 文件，`listen` 必须是回环地址，`ASTER_TOKEN` 必需且至少 32 个可打印 ASCII 字符。Agent 的程序、工作目录和 worktrees_dir 需要绝对路径，校验 1 至 64 个工作槽及 1 至 86400 秒超时。database 可为相对进程工作目录的路径，生产部署仍建议用绝对路径。日志由 tracing 输出至标准输出，/healthz 是存活检查。数据库目录必须提前创建。

systemd 用 sudo scripts/service.sh install server 或 install relay。脚本安装到 /usr/local/bin、/etc/aster、/etc/systemd/system，并为服务设置独立账号；install 只写入程序和配置，不会自动 enable/start 服务。按机器修改 server.toml 的程序和工作目录，配置 Agent 本身的认证，确认目录授权。按 DEVICE_PAIRING.md 配置 relay.toml 的证书。再用 systemctl enable --now aster-server 或 aster-relay-server 启动，journalctl -u 查看日志。upgrade 和 uninstall 复用相同脚本第二参数。升级前备份。启动失败或健康检查失败时恢复旧二进制，配置与数据库需单独恢复，详见 [更新验证](UPDATES.md)。卸载保留配置和数据。

Dockerfile 基于 Ubuntu 26.04，使用当前平台 release 二进制。构建命令如下。

~~~sh
docker build -f deploy/Dockerfile --target server -t aster-server:0.1.0 .
docker build -f deploy/Dockerfile --target relay -t aster-relay:0.1.0 .
~~~

容器以 UID 1000 运行。挂载 /etc/aster 为只读，Server 另挂载可写 /var/lib/aster、工作区及所需 Agent 和依赖，传入 ASTER_TOKEN。选择出站 Relay 或在 Linux 上使用 host 网络连接回环服务。Relay 公开 register 和 devices 的端口。镜像仅包含相应服务与基础系统。

## 在线备份与隔离恢复

以数据库所有者身份操作。两个命令都要求目标及其 SQLite 辅助文件（含 `.lock`）不存在，且接受 Aster 第 6 至 21 版数据库。请使用仅该账号可访问的目录。早于 v6 的数据库可由 Store 打开并迁移，但不能直接作为 backup 源，应先启动支持当前版本的 Server 完成迁移，再备份。备份和恢复都会检查版本、核心表、附件摘要及 SQLite 完整性；恢复另按版本检查项目根与会话工作树字段。快照包含提示词、代码和终端历史，应按敏感资料保管。

```sh
umask 077
aster-server backup /var/lib/aster/server.sqlite /secure/aster-snapshot.db
aster-server restore /secure/aster-snapshot.db /var/lib/aster/recovered.sqlite
```

backup 允许源 Server 正在运行，使用 SQLite 备份接口，不直接复制 WAL 文件。restore 只处理可信快照，写入经过校验的新库。恢复会撤销设备、邀请、分享和 Webhook，关闭定时任务，删除 native_sessions，暂停工作流和已有排队任务所在的会话，并把已批准的工作流审批退回待处理。外部已执行的操作不会回滚。原运行任务记为中断，取消中的任务记为已取消。请先核对工作区、设备和审批，再切换配置中的 database、重启 Server、逐项恢复任务。v13/v14 的项目根与工作树绑定会保留，但目标目录本身不在快照内，缺失时访问仍会失败；配置、证书、Git 仓库和工作树应独立导出与恢复。

### 暂停和重启单个 Agent

从 Agent 管理页选择暂停可以让当前轮次执行完再维护。确认活动清单为空之后再升级。停止会请求中断，重启会放弃外部程序的续接记录，通过已完成的历史重新构造上下文。它们都不重复提交被中断的轮次，均不需要重启整个 Server。队列和限制跨 Server 重启保存。升级数据库版本（当前 v21）前先保存旧数据库快照。v13 增加项目根，v14 增加会话工作树记录，v15–v20 依次增加回合回退、模型选择、登记项目、文件快照、项目权限和技能来源，v21 增加按主体隔离的 Later；回退旧版本时应使用对应迁移之前的快照，不能直接打开新版本数据库。
