# 平台矩阵 · 2026-12-31

**界面与安装包状态单独核验。** 下表记录可复查的构建和测试结果，产品级场景另见[跨端验收表](ACCEPTANCE.md)。

|角色|平台|已构建与验证|尚未验收|
|---|---|---|---|
|Server、Relay|Linux x86_64|Release、回环测试、Docker 镜像、临时 systemd 升级和回退|生产服务安装、升级迁移与压力测试|
|Server、Relay|Linux aarch64|Release、更新校验、中继故障与审批回归、Docker 镜像|真实部署与升级|
|CPUI Desktop|Linux x86_64|S108 单可执行内嵌主机与退出离线，S109 工作台十场景 Xvfb；461fa54 预览期 DEB、AppImage 和 Arch PKGBUILD|当前版本的旧 glibc、原生 Wayland、Arch 安装与安装包复核|
|CPUI Desktop|Windows x64|461fa54 预览期 MSI、NSIS EXE；当前分支仅 x86_64-pc-windows-gnu 编译检查|当前版本的 MSI/NSIS 重新打包、安装卸载、升级与签名|
|CPUI Desktop|macOS|461fa54 预览期 arm64 和 x86_64 APP 与 DMG，Intel 目标经 Rosetta 测试|当前版本打包、原生 Intel 设备、Developer ID、公证与 stapling|
|[Android](https://github.com/NEO-ASTER-AI/Aster-Android)|Kotlin 原生 View|APK、AAB 调试构建及临时密钥 Release 验签，API 35 模拟器完成 HTTPS 登录、前台恢复、回答问题、查询用量、引用记忆、审批写入和终端重连|真机 TLS、后台恢复、推送、发布签名|
|[iOS](https://github.com/NEO-ASTER-AI/Aster-iOS)|SwiftUI|模拟器 APP 明暗外观、HTTPS 邀请注册、看板、记忆引用、写入审批、PTY、工作流提问、用量、Agent 暂停恢复和本轮补充，未签名设备 ARM64 归档|真机、证书、IPA、TestFlight 与推送|
|[OpenHarmony](https://github.com/NEO-ASTER-AI/Aster-HarmonyOS)|ArkUI API 23|Linux x86_64 上编译 ArkTS，Hvigor 生成未签名 HAP，校验清单、字节码、看板、提问和进度组件、资源及临时签名|设备安装与运行、界面截图|
|[HarmonyOS](https://github.com/NEO-ASTER-AI/Aster-HarmonyOS)|ArkUI|同一套 ArkTS 源文件，Node 运行请求构造逻辑与临时 Server 互通|HarmonyOS 产品 SDK、签名 HAP、真机与推送|

原生客户端自 2026-12-30 起在独立仓库维护和运行 CI，主仓不再包含其源码或移动工作流，表中移动端结果来自各自仓库或迁移前的历史记录。桌面安装器行中的 461fa54 预览证据不含 S108 内嵌主机与 S109 工作台，不能作为当前版本的安装验收。

S114 补充当前源码对接：Android 增加当前分支 upstream 审批推送、项目权限和 waiting/decision，Robolectric 20 项通过；iOS 统一 managed 项目权限失败关闭与 Inbox 历史/等待展示，协议和源码检查通过；HarmonyOS 修正 managed/configured 项目能力路由及 waiting/decision，Node 合约和 OpenHarmony HAP 构建通过。上述不是新一轮模拟器或真机证据，iOS 仍需 Mac/Xcode，Android/HarmonyOS 仍需设备 UI、后台和 TLS 验收。
