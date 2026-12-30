# 跨端验收记录

对应任务书第十四节。以下是截至 2026-12-30 的工程证据。通过仅限表中指定的路径。移动平台的网络、后台和证书状态需要在独立设备端复测。

|编号|验收场景|当前结果和证据|尚需核验|
|---|---|---|---|
|01|桌面连接本地 Server|Linux 通过。tests/desktop.py 启动两个独立程序，完成审批和产物生成|Windows 与 macOS 安装后的完整操作|
|02|桌面连接远端 Server|本机 OpenSSH 转发通过，人工断开通道后再审批|异地网络和代理环境|
|03|Android 连接|API 35 模拟器和 JVM 已通过独立配对凭据、HTTPS 会话、调度、审批与 PTY 测试|真机配对、TLS 和任务执行|
|04|iOS 连接|新版 SwiftUI 到达看板和对话，iPhoneOS ARM64 归档通过。原生联调中途被系统保存密码提示遮挡，需复测|签名应用、证书导入与真机会话|
|05|HarmonyOS 连接|RemoteHost.ets 的请求验证通过，Node 替换 NetworkKit，核验过期问题拒绝和按版本评论。OpenHarmony SDK 已构建未签名 HAP|商业 SDK、签名、ArkUI 和真机 TLS|
|06|多设备访问同一服务|tests/relay.py 的证书操作员、查看者与审批者访问同一会话通过|实体设备同时使用|
|07|一个设备管理多台主机|桌面当前窗口记录和移动端主机入口已实现|不同认证方式间切换及持久化隔离|
|08|手机远程创建 Agent|会话可选已配置的 Agent|手机注册新 Agent 和生命周期管理|
|09|手机发起 Coding 任务|服务端 Codex 实际只读回复、移动请求构造已分开验证|真机发起完整回合并检查用量|
|10|离线后 Agent 继续执行|tests/relay.py 关闭中继期间服务端命令完成|系统挂起真实手机后的完整回合|
|11|移动恢复后同步|Android API 35 从系统桌面返回后收到问题，回答结果和已读状态通过 Server 核对|三端系统回收进程后的恢复|
|12|手机审批|独立设备凭据通过中继恢复并审批文件，拒绝重复操作和无权访问|真机推送跳转后审批|
|13|手机查看 Diff|服务端暂存区差异与 Git 工作树有回归用例|真机长 Diff 的滚动与显示|
|14|手机操作终端|服务端 PTY 输入、调整和回放通过，HarmonyOS 协议用例通过|真机软键盘、控制序列和窗口自适应|
|15|网络切换|临时停止中继与 SSH 转发后恢复|Wi-Fi 与蜂窝切换、VPN 与弱网|
|16|Relay 故障|服务端任务和待审文件请求在故障期间保留|多 Relay 自动择路和故障转移|
|17|Server 重启|会话、排队任务和工作流审批恢复。运行中外部任务标记为中断|部署侧故障注入及持久卷丢失|
|18|撤销设备|令牌与证书撤销、既有 TLS 通道断开通过|硬件密钥与多端登出提示|
|19|非授权访问|无效令牌、过期邀请、错误角色、未登记证书和重复决定均有拒绝测试|独立部署安全评审|
|20|多会话并发|independent_sessions_and_cancellation 验证跨会话执行、同会话排队、取消和超时|长时间压力与资源限额|

## 可复查的入口

- [真实 SSH 和双层 TLS 回环](REMOTE_TESTING.md)与 [Server 测试](../apps/server/tests/runtime.rs)。
- [桌面交互](../tests/desktop.py)、[Android 模拟器](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/apps/android/smoke.sh)、[iOS 模拟器](https://github.com/NEO-ASTER-AI/Aster-iOS/blob/main/apps/ios/smoke.sh)、[HarmonyOS 协议](https://github.com/NEO-ASTER-AI/Aster-HarmonyOS/blob/main/tests/harmony-contract.mjs)。
- [安全边界](SECURITY.md)和[数据库恢复](SERVER_DAEMON.md)。断线、服务重启和快照还原是三个独立场景。

## 下一轮真机复测

为每台测试设备创建独立、短期的邀请，先验证低权限请求被拒绝，再从直连管理员界面授予相应角色。使用无敏感信息的独立 Git 仓库并记录版本、设备系统、连接方式和事件序号。让一台设备提交修改，另一台审批。中途切换网络，确认磁盘写入只发生一次。重复提交、令牌撤销或内容变更时必须拒绝。不向移动端分发管理员主令牌。证书、令牌、一次性邀请码及真实源码不应出现在截图和日志中。
