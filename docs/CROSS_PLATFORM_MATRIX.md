# 平台矩阵

|角色|平台|构建和验证|
|---|---|---|
|Server、Relay|Linux x86_64|本机 Release、回环集成、Docker 构建|
|Server、Relay|Linux aarch64|44aef02 Actions Release 构建、中继测试和 Docker 通过|
|CPUI Desktop|Linux x86_64|Xvfb 窗口、CPUI 测试、cargo-packager|
|CPUI Desktop|Windows x64|44aef02 NSIS、MSI 已构建，安装、签名和升级待验证|
|CPUI Desktop|macOS|44aef02 两种架构的 APP 与 DMG 均已构建，Mach-O 架构已核对，签名与公证待验证|
|Android|Kotlin / 原生 View|Kotlin 编译检查通过，Actions 调试 APK/AAB 通过，设备联调待测|
|iOS|SwiftUI|0e316bc 通过 Xcode 模拟器构建，含 arm64 和 x86_64，签名与真机待验证|
|HarmonyOS|ArkUI|真实 Server 线协议测试通过，缺少官方 SDK，ArkUI 与 HAP 待验证|
