# 移动端设计

以 aster-protocol 的 Call、Reply、Session、Task 和 Event 为共享契约。候选实现为共享 Rust 远端客户端、异步请求队列及事件解码，在 JNI、Swift C ABI、HarmonyOS N-API 之间交换 UTF-8 缓冲区，明确所有权和回收。平台密钥库若不允许导出客户端私钥，需通过系统 TLS 适配器调用密钥。仅暴露远端请求，移动包排除进程管理和 Server。

规划使用 FCM、APNs、Push Kit。通知只传任务标识，恢复前台后从游标补齐并重新获取审批状态。一个设备可保存多个主机，数据缓存以可信主机身份分区。共享 Rust 桥接、系统推送和真机恢复尚未验证。各平台当前的编译与运行记录见 [平台矩阵](CROSS_PLATFORM_MATRIX.md)。

## 已接入的原生路径

Android 先用 Kotlin 和 Android 原生 View，使用平台 KeyChain 选取设备身份，文档选择器导入独立 Server CA。Relay 模式必须同时选取二者，直连使用系统信任的 HTTPS 域名。应用从后台返回后重新获取历史并重建订阅。代码用 SDK 36 的 android.jar 和 Kotlin 2.2.20 编译检查通过。原生构建用 Gradle 9.2.1 在仓库根执行 gradle -p apps/android assembleDebug bundleDebug。

iOS 客户端使用 SwiftUI、临时 URLSession 和 Security 框架，支持系统 HTTPS 或选取 DER 格式 Server CA、PKCS#12 客户端身份和本机解锁口令。进入 apps/ios 运行 xcodegen generate 后用 Xcode 打开生成的项目。CI 目标是无签名模拟器构建，真机需配置签名团队。

三个客户端直接按 v1 JSON 访问会话、发送、历史、审批、取消和事件游标。此阶段复用线协议，原生层持有证书，尚未接入共享 Rust FFI。应用返回前台后恢复订阅，未接入系统推送。

HarmonyOS 工程在 apps/harmony，参考 OpenHarmony 的 [NetStack 声明](https://github.com/openharmony/interface_sdk-js/blob/master/api/%40ohos.net.http.d.ts)。使用 Stage 模型和 ArkUI。选择 API 23 以禁用重定向，实际版本名与 Hvigor 配置待官方 SDK 校验。Relay 模式要求预置应用沙箱 filesDir 中的 inner.pem、device.pem 和 device.key，并在连接时指定 Server 公钥 SHA-256 pin。未接入系统文件导入、HUKS 或设备管理。用匹配版本的 DevEco Studio 打开工程，配置签名后以 assembleHap 构建。已验证 JSON 请求契约，尚未验证完整 ArkTS 编译。

## 本轮原生控制

Android 与 iOS 粘贴桌面邀请、确认 HTTPS 地址后请求配对。客户端向管理员展示指纹。仅持久化申请到的设备凭据，Android 使用 [Android Keystore](https://developer.android.com/privacy-and-security/keystore) 支持的 AES-GCM，iOS 使用 [Keychain](https://developer.apple.com/documentation/security/keychain-services)。移除本地凭据后仍需在管理员端撤销设备。HarmonyOS 手动输入邀请 ID 和六位码，凭据只随本次进程保留。

三端已编写会话审批、文件浏览、文本修改审批、Git 只读视图、多终端输入、Ctrl+C、事件回放。终端是有限长度的输出视图，尚未实现完整 VT 仿真或自适应尺寸。Android、iOS 增加会话分支与归档恢复。Android 使用 SDK 36 的 Kotlin 类型检查，Actions 生成调试 APK 和 AAB。iOS 通过 Xcode 模拟器构建。Kettu 设备列表为空，无真机联调结论。HarmonyOS 传输契约测试见 TESTING.md。

## 连接页

令牌登录和邀请配对独立显示。Android 和 iOS 可展开证书中继、移除当前选择，配对需要再次确认目标主机。Android 使用系统 KeyChain 和原生 View，iOS 保留 SwiftUI 颜色与无障碍语义，HarmonyOS 以 ArkUI 输入邀请码。三个应用使用同一份 Aster 图标资源。

## 模拟器截图

Android API 35 启动原生 APK 后通过控件树定位「邀请配对」并点击，核对申请按钮出现。iOS Simulator 使用同一构建切换系统明暗外观。连接地址被修改时，两个应用都会清空表单令牌和当前证书选择。模拟器没有使用实际设备凭据或第三方账户。

|Android 登录|Android 邀请|iOS 浅色|iOS 深色|
|---|---|---|---|
|![Android 登录](screens/android-login.png)|![Android 配对](screens/android-pairing.png)|![iOS 登录](screens/ios-login.png)|![iOS 深色](screens/ios-dark.png)|

## Android 工作区

连接到指定 Host 后按会话在内存中隔离草稿。标注引用的记忆 ID 和版本，修改或删除后取消本地引用。文件通过系统文档选择器有界读取，工作区传输限制 1 MiB，消息图片和文本遵循 Server 上限。原文与修改后的内容一同提交 Server 审批。Git 写操作也由 Server 按批准时的状态执行。工作区入口按 status.data.access 动态生成。

前台获取事件游标再拉取历史快照，按新事件合并刷新。Activity 停止时不再发起轮询，回到前台从原有游标继续。终端显示 S49 画面，支持特殊键、修改窗口尺寸和重连。主动终止需确认。应用销毁时未发送的草稿不会写入磁盘。

## iOS 工作区

SwiftUI 依照原生语义色和字号展示手绘欢迎页、服务器概览及会话看板。会话支持分支、交接、子代理和队列管理。图片由 PhotosPicker 和 FileRepresentation 取回，普通文件通过系统文件选择器读入。ImageIO 在解码前检查尺寸，CryptoKit 校验下载摘要。当前会话的草稿及请求 ID 仅在视图内保存，离开会话前请先发送。远端工作区的文档可直接引用到当前消息。审批页区分原文和修改内容，Git 操作由服务器校验并审批。S49 画面用于前台重连、特殊按键和尺寸切换。
