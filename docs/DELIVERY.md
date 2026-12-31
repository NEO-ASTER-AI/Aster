# Aster 0.1.0 开发预览 · 2026-12-29

> 本文是 v0.1.0-preview.1 / 461fa54 的历史交付记录。预览包不含后续单可执行内嵌主机（S108）或工作台重排（S109），当前状态以 [路线图](ROADMAP.md)、[测试记录](TESTING.md) 和源码为准。

[Aster 仓库](https://github.com/NEO-ASTER-AI/Aster) 已公开。维护者可在 Releases 查看未发布的预览草稿，目标为提交 461fa54。预览编号为 v0.1.0-preview.1。上传的 13 份分发文件及 SHA256SUMS 共 14 项，已通过 GitHub 返回的大小和 SHA-256 逐一核对。未创建正式版本标签。

本轮可复测的主流程是创建会话、提交任务、查看文件差异、跨设备审批、断线恢复、生成产物，以及独立部署和维护 Server。生产发布前需要完成真机、平台签名和第三方许可复核。完整场景状态见[跨端验收表](ACCEPTANCE.md)。

[桌面截图](CPUI_ANALYSIS.md) · [移动端截图](MOBILE_ARCHITECTURE.md) · [平台构建](CROSS_PLATFORM_MATRIX.md)

[桌面与服务端流水线](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52416108927)和[移动端流水线](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52415934044)均已通过。预览时本地 36 项 Rust 测试全部通过，另有独立协议、原生 UI 与打包检查；后续全工作区测试数量见 TESTING.md，不能把 36 当作当前数量。

## 来源和实现边界

研究基线为 Kettu v0.1.112，提交 b72a0ba6428f646149afeeb6341175d8a4e7a7e1。[研究记录](RESEARCH.md)和[功能矩阵](FEATURE_MATRIX.md)索引了 877 个上游协议入口。已定位入口只证明其存在，不能推断所有分支、隐藏交互或供应商服务都已对等实现。

预览时 Server 独立执行任务。Desktop 使用 CPUI 0.4.3 和 HostRuntime，移动端只请求远程服务。Relay 可见连接元数据，不持有内层 TLS 的解密密钥。连接独立 Server 时，Desktop 关闭与 Relay 断线都不触发任务取消；S108 新增的自管内嵌主机则随 Desktop 退出停止。Server 进程重启会中断外部 Agent 和 PTY，恢复会话历史与可继续的队列，数据库恢复使用另一套隔离流程。

## 改动和可核验路径

|范围|代码入口|本轮证据|
|---|---|---|
|S13–S18 Agent 接入、配对与文件审批|crates/aster-runtime、aster-execution、aster-storage，apps/server/src/auth.rs|ACP 文件回调、原内容核对、角色、令牌轮换、证书撤销和拒绝过期请求|
|S19–S24 会话与工作区|crates/aster-protocol、aster-runtime、aster-execution|检索、排队、分支、收件箱、用量、Git 变更和工作树。实际 Codex CLI 只读回合单独通过，其他模型不能由协议夹具推断|
|S25–S27 桌面体验|apps/desktop/src 下的 design、thread、workspace、connection|深色分屏、窄窗口文件审核、二维码生成，见[窗口截图](CPUI_ANALYSIS.md)|
|S28–S31 工作流与产物|crates/aster-workflow、aster-artifact、apps/desktop/src/studio|冻结运行快照、审批重启续接、条件分支、评论版本和撤销分享。CPUI 用真实 Shell 工具链验证，不消耗模型额度|
|S32–S34 技能与自动化|apps/server/src/extensions.rs、crates/aster-mcp、aster-storage|本地声明式技能、MCP 工具审批、定时触发、Webhook 去重和撤销|
|S35、MOB01–MOB03 原生客户端|[Aster-Android](https://github.com/NEO-ASTER-AI/Aster-Android)、[Aster-iOS](https://github.com/NEO-ASTER-AI/Aster-iOS)、[Aster-HarmonyOS](https://github.com/NEO-ASTER-AI/Aster-HarmonyOS)|登录与邀请分开，接入审批、文件、Git 和终端。各平台验证深度见[平台矩阵](CROSS_PLATFORM_MATRIX.md)|
|S36–S38 备份与升级|crates/aster-storage/src/snapshot.rs、crates/aster-update、scripts|在线快照、还原后撤销外部授权、测试密钥验签、临时 systemd 服务健康检查及失败回退|
|S39、G15 SSH|crates/aster-host/src/ssh.rs、apps/desktop/src/background.rs|OpenSSH 连接远端回环，保留事件订阅。主动断开 SSH 后从同一审批继续，最终只保存一份产物|

## 复测与分发

[开发环境](DEVELOPMENT.md) · [运行测试](TESTING.md) · [远程场景](REMOTE_TESTING.md) · [部署与备份](SERVER_DAEMON.md) · [验证更新](UPDATES.md)

服务压缩包内含 Server、Relay、更新工具、部署脚本、配置和许可文件。ubuntu-latest 对应 Linux x86_64，ubuntu-24.04-arm 对应 Linux aarch64。桌面安装器由 cargo-packager 0.11.8 生成。macOS APP 位于相应架构的 DMG 中。Arch 的 PKGBUILD 和配套二进制归档须放在同一目录。Android 使用调试签名，iOS 为模拟器应用。下载全部附件后可在该目录运行 `sha256sum -c SHA256SUMS`。摘要仅校验字节一致性。

## 生产前待办

1. 完成 Android、iOS、HarmonyOS 真机配对、审批、离线恢复、推送和权限撤销。HarmonyOS 仍需官方 SDK 与 HAP 签名。移动端共用 JSON 契约，尚未接入 Rust FFI。
2. 验证 Windows 安装升级、macOS Developer ID 与公证、原生应用商店分发、正式更新密钥与恢复演练。继续复核 dispatch 0.2.0 的声明和平台 SDK 条款。
3. 落实项目级授权与进程隔离。文件审批约束 Aster 的写入接口，不能拦截受信 CLI 或终端进程直接访问操作系统。按[安全说明](SECURITY.md)限制服务账户。
4. 按[路线图](ROADMAP.md)继续补齐公共市场与 OAuth、远端 Agent/Provider 和账户管理、Git 推送与 PR 写操作、系统通知、Agent 浏览器自动化与 Computer Use、跨网络设备桥接、macOS 远程桌面、NAT 穿透和多中继自动择路。本地 WASM 文本插件、人工浏览器、本机设备投屏及 Linux 远程桌面不再计作未开始。附件草稿跨设备同步、大文件分片与记忆供应商另列，其他缺口保留在矩阵中。

## 预览后进展 · 2026-12-30

上述草稿固定在 461fa54，之后到 S109 的改动均不在该预览包中，需重新构建。历史上，12-30 的 [Linux 验证](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52605020583/job/162780400251)、[Windows 验证](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52605020583/job/162780400512)、[Android 模拟器](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52605310167/job/162781854014) 已完成，移动 CI 自 2026-12-30 起已迁至各独立仓库。

截至 2026-12-31，S108 的单可执行内嵌主机、S109 的工作台、S110 的会话侧栏、S111 的首轮记忆/工作树/Git 审批推送、S112 的总览与 Composer 交互、S113 的两栏收件箱、S114 的持久化 Later 及 S115 的 Harness 目录已在 Linux Xvfb 验证，当前全工作区为 370 项 Rust 测试通过、2 项环境忽略；当前截图见 [CPUI 分析](CPUI_ANALYSIS.md#当前工作台--s108s115)，跨平台边界见[平台矩阵](CROSS_PLATFORM_MATRIX.md)。S110 的 DEB、AppImage 和 pacman 源码包已验证，S111–S115 尚未重新打包；这不替代 Windows、macOS、真实托管远端和真实在线账户验收。移动端 S114 协议对接另见[移动端说明](MOBILE_ARCHITECTURE.md#s114-项目权限通知状态与推送对接)。
