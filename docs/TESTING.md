# 验证记录 · 2026-12-28

Ubuntu 26.04 x86_64，Rust 1.100.0。cargo fmt --all --check、cargo clippy --offline --locked --workspace --all-targets -- -D warnings、cargo test --workspace --locked --offline --all-targets、cargo build --release --locked --workspace 通过。cargo tree 的 normal 边中 Server 无 CPUI 和 Desktop，Relay 服务无执行和存储 crate。

|验证项|实际覆盖|结果|
|---|---|---|
|disconnect_replay_and_fork|临时 TCP Server、错误令牌、重复 UUID、断线期间命令完成、游标、改名和 Fork|通过|
|approval_is_single_use_and_survives_client_change|独立 Python ACP 测试进程、跨客户端同意与拒绝、重复决定|通过|
|independent_sessions_and_cancellation|会话内排队、另一会话独立完成、两种取消和超时|通过|
|crash_marks_interrupted_and_runs_queue_once|数据库独占、杀死 Server、重启、在途标记和排队恢复|通过|
|theme_virtual_sessions_and_prompt_dispatch|CPUI 测试窗口、万条会话可见范围、主题、切换、改尺寸、发送动作|通过|
|tests/relay.py|独立 Release 进程、临时双向证书、设备白名单、中继下线和重连|通过|
|Xvfb|CPUI X11 窗口显示本机 Server 的 uname -sr 结果|通过|
|cargo-packager 0.11.8|JSON Schema 验证，deb、AppImage、pacman 生成，检查 DEB 归档内许可证|通过|
|Docker|本机两个 Linux 镜像构建|通过|

测试进程只在 tests 下使用。未验证真实供应商账号和模型生成、移动平台、正式系统服务安装、旧版 glibc、签名、长时间运行和产品验收。TCP 回环和 Xvfb 需允许创建 socket。

[首轮 CI](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52322041683) 中 Linux x86_64 和 aarch64 服务构建、Relay 实验和 Docker 均通过，Linux 桌面打包通过。[Android 调试构建](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52323884724) 已生成 APK 和 AAB 并下载检查。原生工程加入后 apps/* 导致 Cargo 误读 Android 为 Rust 包，改为显式列出 apps/desktop、apps/server、apps/relay，并重跑本机格式、Clippy 和测试通过。

## 工作区增量

目前 8 项 Rust 测试全部通过。scoped_files_and_real_git 覆盖关闭能力时的拒绝、相对路径、绝对路径、父目录、外部符号链接、目录、读取、真实 Git init/add、状态和暂存 Diff。pty_reconnect_resize_and_replay 建立真实 PTY，检查另一个 Session 无权改尺寸，重连发送 stty size 并重放输出。workspace_tabs_dispatch_session_scoped_requests 检查 CPUI 标签和新建终端发出的请求。中继测试还验证 /healthz 和 /metrics。最终 Linux AppImage 在独立 Xvfb 通过 --appimage-extract-and-run 启动并显示服务数据。

首轮 Windows x64 NSIS 和 MSI 打包成功并取回，文件格式核对通过。该版本早于工作区接口。macOS ARM 任务遇到 GitHub 托管容量限制，新增 Intel Mac 矩阵和模拟器任务。

## 版本 4009bd4

[跨平台作业](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52327832052) 的 Linux 桌面、Windows x64 桌面、Linux x86_64 和 ARM64 服务四个作业已通过。Windows-GNU 桌面目标本机 cargo check 也通过。CI 的 NSIS、MSI、DEB、AppImage、Arch tar.gz 与 PKGBUILD、两种架构的服务二进制已取回 dist/4009bd4。连同 Android 调试产物共生成并复核 14 个文件的 dist/SHA256SUMS。清单用于本机一致性检查。软件签名验证待实现。

[iOS Intel 模拟器任务](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52325256668) 未能获取托管 Runner，被平台取消。未产出 IPA。HarmonyOS JSON 文件通过解析，ArkTS 编译和 HAP 尚待官方 SDK。
