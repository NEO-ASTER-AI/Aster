# 远程测试

运行 cargo build --locked -p aster-server -p aster-relay-server 后执行 python3 tests/relay.py。依赖 OpenSSL、Python 3、可用的本机 TCP 回环。脚本临时签发两套 CA，先以登记证书读状态，再使用同 CA 签发但未列入名单的设备测试拒绝。经中继提交 /bin/sh 固定测试命令，停止 Relay，直连核对任务输出，重启 Relay 再看状态。临时目录退出时清理。

待测包括真实公网、跨设备和多 Server 切换、移动后台、推送、活跃连接撤销、密钥轮换、重放、Wi-Fi/蜂窝切换、多中继择路、长时间压力、终端及文件回放。
