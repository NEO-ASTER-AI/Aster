# 平台矩阵

|角色|平台|构建和验证|
|---|---|---|
|Server、Relay|Linux x86_64|本机 Release、回环集成、Docker 构建|
|Server、Relay|Linux aarch64|首轮 Actions Release 构建、中继测试和 Docker 通过|
|CPUI Desktop|Linux x86_64|Xvfb 窗口、CPUI 测试、cargo-packager|
|CPUI Desktop|macOS、Windows|Actions 配置，签名、公证、安装和升级待验证|
|Android|Kotlin / 原生 View|Kotlin 编译检查通过，Actions 调试 APK/AAB 通过，设备联调待测|
|iOS|SwiftUI|已接入 SwiftUI，Xcode 构建和签名待验证|
|HarmonyOS|ArkUI|原生项目已建，缺少官方 SDK，HAP 待验证|
