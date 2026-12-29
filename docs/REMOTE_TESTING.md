# 远程测试

运行 cargo build --locked -p aster-server -p aster-relay-server 后执行 python3 tests/relay.py。依赖 OpenSSL、Python 3、可用的本机 TCP 回环。脚本临时签发两套 CA，先以登记证书读状态，再使用同 CA 签发但未列入名单的设备测试拒绝。经中继提交 /bin/sh 固定测试命令，停止 Relay，直连核对任务输出，重启 Relay 再看状态。临时目录退出时清理。

待测包括真实公网、跨设备和多 Server 切换、移动后台、推送、硬件密钥轮换、重放、Wi-Fi/蜂窝切换、多中继择路、长时间压力、终端及文件回放。

Linux 可选的 SSH 桌面测试需要 OpenSSH 服务端、客户端、Xvfb 及 tests/desktop.py 的依赖。先构建工作区，确保临时目录所在的项目路径满足 sshd 的 StrictModes。测试使用临时密钥和配置、回环监听，禁止登录会话并限制唯一转发目的地，不更改系统的 sshd 配置。测试中等待工作流审批，断开该桌面测试进程的 SSH 子进程，再批准并验证只有一份产物。

```sh
PYTHONDONTWRITEBYTECODE=1 xvfb-run -a -s '-screen 0 1440x960x24' python3 tests/desktop.py --studio --ssh
```

中继测试另将 Server 的工作目录限制到临时项目。证书操作员发起修改，令牌查看者只能看到脱敏审批且无法同意。停止 Relay 后直连检查请求仍存在。重启 Relay 后由另一台独立授权的审批者读取变更并批准，确认文件只写一次且重复审批失败。撤销审批者后再次访问返回 401。测试客户端是本机独立 TLS 连接，未使用手机或真实公网。
