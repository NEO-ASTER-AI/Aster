# 校验更新和恢复服务

`aster-update` 是独立的 Rust 命令行工具，供维护人员检查和下载稳定版。它不会安装程序、执行下载的文件或接触 Agent 凭据。开发预览没有配置正式更新源。部署前通过独立可信渠道提供 Ed25519 公钥的十六进制文本文件（原始 32 字节对应 64 个十六进制字符）。切勿从下载包本身获取信任根。示例中的域名需替换为实际部署的镜像。

```sh
cargo build --locked --release -p aster-update
target/release/aster-update check services https://updates.example.org/ /etc/aster/public.hex
mkdir -m 700 staging
target/release/aster-update fetch services https://updates.example.org/ /etc/aster/public.hex staging
```

将 services 换成 desktop 可下载当前平台的桌面包。目标取执行工具的系统及处理器，如 services-linux-aarch64。私有 CA 可用 ASTER_UPDATE_CA 指向 PEM 文件。使用和已安装程序同版本的更新工具，它只与自身编译版本比较，不扫描主机上的其他安装。每个版本升级后同步更换工具。该方案不提供跨版本的最高已见版本记录、在线密钥轮换或透明日志。

## 维护镜像

构建主机在可信工作区检查包内容和签名后，由持有发布密钥的独立签名机生成目录。以下命令需要 Python 3.11+ 和 OpenSSL 3，参数为目标、安装包、Ed25519 PEM 私钥和现有的私有暂存目录。私钥应存放在仓库外，禁止上传。签名前核对工作区版本和对应安装包，工具不解析平台安装器内的版本。

```sh
python3 scripts/update-feed.py services-linux-x86_64 bundles/server-ubuntu-latest-0.1.0.tar.gz /secure/signing.pem staging
```

只发布生成的目标子目录。每个目标有一个安装包、一份 UTF-8 release.json 和对清单原始字节的 64 字节分离签名 release.json.sig。镜像不可改写字节或跳转。默认有效期 30 天。发布者需在到期前更新清单。客户端验证签名、产品、平台、版本、时效、文件名和大小上限，下载时报告进度。核对长度和 SHA-256 后才以新文件落盘。失败后重新下载，不覆盖既有文件。安装器本身仍须通过平台代码签名检查。桌面内更新提示、差分续传、商店更新、正式签名及公证另行验收。

## 服务升级

解包前确认目标与版本，先按 [SERVER_DAEMON.md](SERVER_DAEMON.md) 备份。只在受信任、普通用户无法改写的目录中以管理员身份执行 `scripts/service.sh upgrade server` 或 `scripts/service.sh upgrade relay`。脚本检查本机回环健康端口（Server 8787，Relay 9445），可用 ASTER_HEALTH_PORT 指定实际端口；Relay 健康检查还要求 relay.toml 配置 monitor。需要 curl、flock 和 systemd。升级时同一单元只能有一个操作。已运行的服务须先通过健康检查，重启后需连续两次返回 ok。启动或健康检查失败时恢复旧二进制，重启并重新检查，升级命令仍以非零状态退出。回退不会撤销数据库迁移、写入或外部进程副作用，跨数据库版本前请另行测试快照恢复。
