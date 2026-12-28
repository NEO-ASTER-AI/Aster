# 平台矩阵

|角色|平台|构建和验证|
|---|---|---|
|Server、Relay|Linux x86_64|本机 Release、回环集成、Docker 构建|
|Server、Relay|Linux aarch64|Actions 配置，待验证|
|CPUI Desktop|Linux x86_64|Xvfb 窗口、CPUI 测试、cargo-packager|
|CPUI Desktop|macOS、Windows|Actions 配置，签名、公证、安装和升级待验证|
|Android|Compose|待集成 SDK，APK/AAB 待构建|
|iOS|SwiftUI|需要 Xcode 和签名，IPA/TestFlight 待验证|
|HarmonyOS|ArkUI|需要官方 SDK，HAP 待验证|
