# 平台矩阵 · 2026-12-29

**界面与安装包状态单独核验。** 下表记录可复查的构建和测试结果，产品级场景另见[跨端验收表](ACCEPTANCE.md)。

|角色|平台|已构建与验证|尚未验收|
|---|---|---|---|
|Server、Relay|Linux x86_64|Release、回环测试、Docker 镜像、临时 systemd 升级和回退|生产服务安装、升级迁移与压力测试|
|Server、Relay|Linux aarch64|Release、更新校验、中继故障与审批回归、Docker 镜像|真实部署与升级|
|CPUI Desktop|Linux x86_64|Xvfb、回环与 OpenSSH、cargo-packager 的 DEB、AppImage 和 Arch PKGBUILD|旧 glibc、原生 Wayland、Arch 安装|
|CPUI Desktop|Windows x64|MSI、NSIS EXE|安装卸载、升级与签名|
|CPUI Desktop|macOS|arm64 和 x86_64 APP 与 DMG，Intel 目标经 Rosetta 测试|原生 Intel 设备、Developer ID、公证与 stapling|
|Android|Kotlin 原生 View|APK、AAB 调试构建及临时密钥 Release 验签，API 35 模拟器完成 HTTPS 登录、前台恢复、回答问题、查询用量、引用记忆、审批写入和终端重连|真机 TLS、后台恢复、推送、发布签名|
|iOS|SwiftUI|模拟器 APP 明暗外观、HTTPS 邀请注册、看板、记忆引用、写入审批、PTY、工作流提问、用量、Agent 暂停恢复和本轮补充，未签名设备 ARM64 归档|真机、证书、IPA、TestFlight 与推送|
|OpenHarmony|ArkUI API 23|Linux x86_64 上编译 ArkTS，Hvigor 生成未签名 HAP，校验清单、字节码、看板、提问和进度组件、资源及临时签名|设备安装与运行、界面截图|
|HarmonyOS|ArkUI|同一套 ArkTS 源文件，Node 运行请求构造逻辑与临时 Server 互通|HarmonyOS 产品 SDK、签名 HAP、真机与推送|

[桌面及服务构建](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52416108927) 使用 461fa54。[移动端构建](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52415934044) 使用 cef8c75。两次提交之间只有 Relay 回归脚本和远程测试文档变化。
