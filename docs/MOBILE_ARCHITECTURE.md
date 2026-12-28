# 移动端设计

以 aster-protocol 的 Call、Reply、Session、Task 和 Event 为共享契约。候选实现为共享 Rust 远端客户端、异步请求队列及事件解码，在 JNI、Swift C ABI、HarmonyOS N-API 之间交换 UTF-8 缓冲区，明确所有权和回收。平台密钥库若不允许导出客户端私钥，需通过系统 TLS 适配器调用密钥。仅暴露远端请求，移动包排除进程管理和 Server。

Android 采用 Kotlin/Compose、Keystore 和 FCM；iOS 采用 SwiftUI、Keychain 和 APNs；HarmonyOS 采用 ArkTS/ArkUI、HUKS 和 Push Kit。通知只传任务标识，恢复前台后从游标补齐并重新获取审批状态。一个设备可保存多个主机，数据缓存以可信主机身份分区。三端原生工程、桥接、推送和真机恢复尚未验证。
