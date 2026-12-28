# 平台矩阵

|角色|平台|构建和验证|
|---|---|---|
|Server、Relay|Linux x86_64|本机 Release、回环集成、Docker 构建|
|Server、Relay|Linux aarch64|Actions 配置，待验证|
|CPUI Desktop|Linux x86_64|Xvfb 窗口、CPUI 测试、cargo-packager|
|CPUI Desktop|macOS、Windows|Actions 配置，签名、公证、安装和升级待验证|
|Android|Kotlin / 原生 View|Kotlin 编译检查通过，APK/AAB 待验证|
|iOS|SwiftUI|已接入 SwiftUI，Xcode 构建和签名待验证|
|HarmonyOS|ArkUI|需要官方 SDK，HAP 待验证|
