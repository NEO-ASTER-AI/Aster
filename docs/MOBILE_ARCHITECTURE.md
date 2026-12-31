# 移动端设计与仓库边界

原生实现已拆分到 [Aster-Android](https://github.com/NEO-ASTER-AI/Aster-Android)、[Aster-iOS](https://github.com/NEO-ASTER-AI/Aster-iOS) 和 [Aster-HarmonyOS](https://github.com/NEO-ASTER-AI/Aster-HarmonyOS)。本文保留跨端契约与历史设计说明；当前源码、测试命令、签名脚本和截图以对应仓库为准。

以 aster-protocol 的 Call、Reply、Session、Task 和 Event 为共享契约。候选实现为共享 Rust 远端客户端、异步请求队列及事件解码，在 JNI、Swift C ABI、HarmonyOS N-API 之间交换 UTF-8 缓冲区，明确所有权和回收。平台密钥库若不允许导出客户端私钥，需通过系统 TLS 适配器调用密钥。仅暴露远端请求，移动包排除进程管理和 Server。

移动端连接的是统一 Aster 主机，不区分另一套 Desktop 协议。Windows Desktop、macOS Desktop 和 Linux Desktop 运行期间都内嵌与独立 Server 相同的核心，可以被已配对移动设备控制；完整退出桌面应用后该主机离线。独立 Server 则持续在线。连接仍要求设备可访问的 HTTPS 源地址或已配置 Relay，桌面回环地址不能直接供另一台设备访问。

规划使用 FCM、APNs、Push Kit。通知只传任务标识，恢复前台后从游标补齐并重新获取审批状态。一个设备可保存多个主机，数据缓存以可信主机身份分区。共享 Rust 桥接、系统推送和真机恢复尚未验证。各平台当前的编译与运行记录见 [平台矩阵](CROSS_PLATFORM_MATRIX.md)。

## 已接入的原生路径

Android 先用 Kotlin 和 Android 原生 View，使用平台 KeyChain 选取设备身份，文档选择器导入独立 Server CA。Relay 模式必须同时选取二者，直连使用系统信任的 HTTPS 域名。应用从后台返回后重新获取历史并重建订阅。正式 APK 使用 AGP 9.0.0 与 compileSdk 36 构建；Kotlin 2.2.20 用于 android-jvm 视图类型检查。原生构建用 Gradle 9.2.1 在 Aster-Android 仓库根执行 `gradle -p . assembleDebug bundleDebug`。

iOS 客户端使用 SwiftUI、临时 URLSession 和 Security 框架，支持系统 HTTPS 或选取 DER 格式 Server CA、PKCS#12 客户端身份和本机解锁口令。进入 Aster-iOS 仓库根目录运行 xcodegen generate 后用 Xcode 打开生成的项目，当前约定 XcodeGen 2.49.1、iOS 17.0。CI 包含无签名模拟器构建、归档检查和隔离模拟器 XCTest，真机需配置签名团队。

三个客户端直接按 v1 JSON 访问会话、发送、历史、审批、取消和事件游标。此阶段复用线协议，原生层持有证书，尚未接入共享 Rust FFI。应用返回前台后恢复订阅，未接入系统推送。

HarmonyOS 工程在 Aster-HarmonyOS 仓库根目录，参考 OpenHarmony 的 [NetStack 声明](https://github.com/openharmony/interface_sdk-js/blob/master/api/%40ohos.net.http.d.ts)。使用 Stage 模型和 ArkUI。选择 API 23 并禁用重定向。Relay 模式要求预置应用沙箱 filesDir 中的 inner.pem、device.pem 和 device.key，并在连接时指定 Server 公钥 SHA-256 pin。中继证书的导入和硬件密钥仍待适配。已在 OpenHarmony 6.1.0.31 中编译同一套 ArkTS，检查未签名 HAP。原工程为 HarmonyOS default 产品并声明 phone/tablet 设备类型，仍需 HarmonyOS 产品 SDK、签名与实机检查。

## 本轮原生控制

Android 与 iOS 粘贴桌面邀请、确认 HTTPS 地址后请求配对。客户端向管理员展示指纹。仅持久化申请到的设备凭据，Android 使用 [Android Keystore](https://developer.android.com/privacy-and-security/keystore) 支持的 AES-GCM，iOS 使用 [Keychain](https://developer.apple.com/documentation/security/keychain-services)。移除本地凭据后仍需在管理员端撤销设备。HarmonyOS 可粘贴邀请或手动输入邀请 ID 与六位码，配对申请得到的设备凭据使用 [AssetStoreKit](https://developer.huawei.com/consumer/en/doc/harmonyOS-guides/asset-js-add/) 保存，按 HTTPS 地址隔离，仅在设备解锁时可读取。管理员令牌不持久化。

三端注册 `aster://pair` 深链，系统相机或任意扫码器可唤起应用并预填桌面二维码中的邀请。应用不申请相机权限，不因打开链接自动消耗邀请；用户仍须核对主机并主动提交。Android 在切换页面前验证完整邀请和 HTTPS 源地址，处理后清除 Intent 中的一次性码；HarmonyOS 仅经 Want 与内存 AppStorage 交接。自定义 scheme 不提供应用所有权证明，主机确认与后续设备指纹授权仍是安全边界。

三端已编写会话审批、文件浏览与文本修改申请、Git 只读视图和写入申请、多终端输入、Ctrl+C 与事件回放。服务端维护活动终端的 VT100 画面，客户端按游标读取当前行和尺寸。尺寸由用户选择，尚未随窗口自动变化。三端支持会话分支与归档恢复。Android 使用 SDK 36 的 Kotlin 类型检查，Actions 生成调试 APK 和 AAB。iOS 通过 Xcode 模拟器构建。当前没有物理设备联调结论。HarmonyOS 传输契约测试见[独立仓库用例](https://github.com/NEO-ASTER-AI/Aster-HarmonyOS/blob/main/tests/harmony-contract.mjs)，由其 harmony.yml 工作流运行。

## S114 项目权限、通知状态与推送对接

三个客户端都在既有未提交项目支持基础上补齐了同一组协议语义：`Notice.waiting` 只把当前等待项归入待办，已解决历史事件保留在历史列表；`Task.decision` 非空时不再重复显示批准/拒绝按钮。旧 Server 缺少这些字段时按各客户端原有回退展示，不强制要求升级才能建立基本会话。

- Android 在 Git 面板加入“推送当前分支”，只发送无附加字段的 `operation=push` 并沿用现有审批；待审批时禁止重复发起，Viewer 不显示写入口。项目能力按 managed/configured 规则解析，缺失覆盖时失败关闭。当前 Robolectric 为 20 项通过，含本地 bare remote、项目权限、等待态与决定态；未重新运行 API 35 模拟器。
- iOS 统一 `workspaceAccess`：managed 具名项目只接受 `project_access[id]`，缺失即 nil，不能回退到宽松 Agent 权限；无项目、unmanaged 和旧 Server 按原回退。Inbox 也走同一权限入口，等待与历史分开。当前为协议/fixture 与源码检查，未在 Linux 上声称 Swift 编译或 XCTest 通过；Mac/Xcode 和模拟器仍待复核。
- HarmonyOS 的 `sessionAccess` 仅在 managed/configured 规则满足时采用项目覆盖，非 managed 不误用服务端用于诊断的交集；失效项目返回 undefined。多 Agent 合约明确区分交集与 Agent 权限，兼容分支和旧 Server 回退均有断言。`node tests/harmony-contract.mjs` 与 `python3 scripts/open-harmony.py` 通过；Node 仅替代 NetworkKit，HAP 构建不等于真机 ArkUI/TLS 验收。

上述改动都保留各仓库已有未提交项目筛选与创建支持，不把移动端源码搬回主仓。真机、模拟器上的新按钮布局、无障碍、扫码深链、后台恢复和推送仍需在各平台单独验收。

## 连接页

令牌登录和邀请配对独立显示。Android 和 iOS 可展开证书中继、移除当前选择，配对需要再次确认目标主机。Android 使用系统 KeyChain 和原生 View，iOS 保留 SwiftUI 颜色与无障碍语义，HarmonyOS 采用 ArkUI 标签、主机地址确认和可选手动输入。三个应用使用同一份 Aster 图标资源。

## 模拟器截图

Android API 35 启动原生 APK 后通过 `aster://pair` 深链预填邀请，核对「申请配对」按钮并填写设备名。iOS Simulator 使用同一构建切换系统明暗外观。连接地址被修改时，两个应用都会清空表单令牌和当前证书选择。模拟器没有使用实际设备凭据或第三方账户。

|Android 登录|Android 邀请|iOS 浅色|iOS 深色|
|---|---|---|---|
|![Android 登录](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-login.png)|![Android 配对](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-pairing.png)|![iOS 登录](https://github.com/NEO-ASTER-AI/Aster-iOS/blob/main/docs/screens/ios-login.png)|![iOS 深色](https://github.com/NEO-ASTER-AI/Aster-iOS/blob/main/docs/screens/ios-dark.png)|

## Android 工作区

连接到指定 Host 后按会话在内存中隔离草稿。标注引用的记忆 ID 和版本，修改或删除后取消本地引用。文件通过系统文档选择器有界读取，工作区传输限制 1 MiB，消息图片和文本遵循 Server 上限。原文与修改后的内容一同提交 Server 审批。Git 写操作也由 Server 按批准时的状态执行。工作区入口按 status.data.access 动态生成。

前台获取事件游标再拉取历史快照，按新事件合并刷新。Activity 停止时不再发起轮询，回到前台从原有游标继续。终端显示 S49 画面，支持特殊键、修改窗口尺寸和重连。主动终止需确认。应用销毁时未发送的草稿不会写入磁盘。

## iOS 工作区

新版工作区支持置顶、按待办筛选、侧聊、逐条已读和工作流回答。消息先向 Server 确认已读，随后进入会话、工作流或对应的产物版本。回答绑定运行号和节点，批注绑定版本。HTML 以文本呈现。图表按会话和日期查询，提供无障碍说明、逐日切换与横向点选。当前已有独立仓库的 SwiftUI 源码和隔离模拟器 XCTest，真机与签名应用仍单独验收。


SwiftUI 依照原生语义色和字号展示手绘欢迎页、服务器概览及会话看板。会话支持分支、交接、子代理和队列管理。图片由 PhotosPicker 和 FileRepresentation 取回，普通文件通过系统文件选择器读入。ImageIO 在解码前检查尺寸，CryptoKit 校验下载摘要。当前会话的草稿及请求 ID 仅在视图内保存，离开会话前请先发送。远端工作区的文档可直接引用到当前消息。审批页区分原文和修改内容，Git 操作由服务器校验并审批。S49 画面用于前台重连、特殊按键和尺寸切换。

## 鸿蒙工作区

ArkUI 会话页取 Server 游标后拉取历史和待审批项，在前台长轮询。离开页面时使旧请求失效，断线后重新取得快照。重试未改变的草稿沿用相同的请求 ID，修改后另发新请求。工作区根据 Agent 能力显示文件、Git、工作树和终端。文件选择和保存使用系统文档选择器，上传和下载校验 SHA-256。写入和删除附带原文，等待主机裁决。

终端只订阅当前会话中对应终端的变化。退出视图会停止本地轮询，只有确认关闭终端才请求结束远端进程。Android、iOS、鸿蒙设备实测与主机协议验证分开记录。

### 构建边界

用 Linux x86_64、Python 3.11 以上、Node 26、JDK、curl、tar 和 unzip 在 Aster-HarmonyOS 仓库根执行 `python3 scripts/open-harmony.py`。脚本从[公开 SDK 目录](https://repo.huaweicloud.com/openharmony/os/6.1-Release/)及华为软件仓库下载固定版本并校验摘要，也可指定 `OPENHARMONY_ARCHIVE` 复用该版本完整的归档。下载缓存与临时文件需约 9 GiB 可用空间（当时的本地构建记录）。脚本在临时副本中保留应用源码和资源，临时修改 runtimeOS/API 23 与 default/tablet 设备声明，不修改仓库原件。产物路径为 `target/open-harmony/Aster-OpenHarmony-23-unsigned.hap`。

本机实测 6.1.0.31 的 Linux 打包程序会清理其当前目录，脚本为该 Java 子进程再分配空的临时目录。请使用脚本，避免在源码目录直接运行该版打包程序。Hvigor 6.23.7 针对主版本为 0 的 entry 报版本提示，预览阶段保留 0.1.0。这些是当时本地版本记录；Linux 预览器在 6.1.0.31 与 6.1.0.47 缺少动态库，未计入界面验收。

## Android 实际会话

拆分前的 [API 35 模拟器作业](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52499058074/job/162430368641) 在隔离的 HTTPS 回环测试中操作真实 Server。终端运行本地 shell，测试 Agent 使用 `/bin/cat` 以便逐字检查送达的上下文。以下为临时工作区的原始截图。

|深色登录|主机看板|选择记忆|发送前|
|---|---|---|---|
|![深色入口](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-dark.png)|![看板](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-board.png)|![记忆](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-library.png)|![发送前](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-compose.png)|

|收到任务|修改审批|远程终端|
|---|---|---|
|![会话](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-thread.png)|![提交审批](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-approval.png)|![远程终端](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-terminal.png)|

## Android 收件箱和用量 · S60–S62

工作区在前台从状态游标开始长轮询，切页和进入后台会使原来的回调失效。任务生命周期始终由 Server 管理。按照标题、Agent 或提示筛选时保留当前输入，列表每次增加 25 条。会话菜单提供置顶、队列暂停与恢复、侧聊和交接。只有交接与侧聊会复制已完成的回合。

收件箱按已读位置、操作和异常筛选。工作流可查看步骤并按当前节点提交答案。用户可打开被评论的产物版本、批注和解决评论。用量图按 UTC 日期展示输入、输出、缓存和费用，可选会话与范围。切换到累计时使用完整历史。缺失费用不计作零。

本轮回归使用 HTTPS 临时 CA 和一次性邀请创建的维护者凭据。管理员凭据只在测试控制程序与 Server 之间使用。JVM 下运行的 Android 视图已验证暂停和恢复前台、置顶、回答、旧版评论、用量及原有远程操作。系统推送和物理设备仍待验收。

拆分前的 [API 35 原生界面测试](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52605310167/job/162781854014)在进入系统桌面后由另一端启动工作流，再从应用返回、打开通知并回答。用量来自单独的测试 Agent。

|待办看板|工作流通知|回答问题|按日用量|
|---|---|---|---|
|![待办](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-board.png)|![消息](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-inbox.png)|![回答](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-question.png)|![用量](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-usage.png)|

## 鸿蒙工作区和通知 · S63

ArkUI 在工作区出现或回到前台时先取得游标，再读取看板和收件箱。从原游标监听变更，离开页面后丢弃迟到的响应。大批消息增量和终端输出不触发看板的逐块刷新。会话列表保留筛选条件，按 25 条加载。收件箱按 20 条展示，点击通知后先标记对应的序号。

工作流回答带当前节点，产物评论固定版本。系统返回键按详情、收件箱、看板的次序返回。用量图可按会话和时间段筛选，支持相邻日期及累计值。已验证 ArkTS 构建与数据契约，尚未在鸿蒙设备上观察交互和视觉效果。

### 远端 Agent 目录

Android 的 Agents.kt、SwiftUI 的 Agents.swift 与 ArkUI 的 AgentDirectory.ets 入口都在工作区。目录支持按名称、协议、模型和提供方筛选。服务器缺少运行信息时仅展示目录。设备以最近一次 status 中的角色和能力决定允许显示的按钮，服务端独立复核。维护者可以暂停领取、恢复调度、修改并发上限和确认停止或重启。中断请求绑定原始任务清单，确认前若版本或任务集合变化，需要重新核对。操作详情见[接口约定](PROTOCOLS.md)。

Android 的单条和批量已读成功后只刷新收件箱列表，保留当前筛选和导航代次。避免网络迟到的回执把已打开的历史评论覆盖掉。

[Android API 35 目录截图](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-agents.png)来自临时配对后的原生工作区，显示由测试主机实际返回的 Agent 和并发限制。

### 执行中补充指令

三个原生客户端读取 history 中正在运行的任务。只有服务端返回 steerable、当前未等待审批、草稿没有附件或记忆时才显示「补充本轮」。普通发送进入排队，补充指令按当前任务 ID 调用 steer，支持 16 KiB 以内的文本。发送期间编辑草稿不会被上一条回执清空。连接异常后保留草稿，在发送新指令前应核对历史中的送达结果。

客户端按任务显示各条指令的等待发送、等待回执、已送达、需另发一轮、拒绝、未发送或送达未知状态。HTTP 接受请求后仍需等待事件或历史更新。未确认的操作不会自动生成新回合。

### iOS 访问令牌

直接登录默认提供 [SwiftUI PasteButton](https://developer.apple.com/documentation/swiftui/pastebutton) 和独立手动输入入口。用户点击粘贴后仅接收单个可打印 ASCII 令牌，去掉首尾空白，界面显示就绪状态。粘贴不会自动连接。修改主机地址、切换配对或登录成功都会清除当前令牌。手动输入使用 SecureField，设备配对走 Keychain。

Android 以 RemoteHost 和问题 ID 暂存问答草稿，SwiftUI 在会话顶部按问题标识持有回答页。返回对话不提交，拒绝、取消与发送都是显式操作。接到服务端决定或任务状态变化后移除表单。问答未使用应用配置或钥匙串持久化，设备断开期间回合仍受 Server 上的 Agent 超时配置限制。

ArkUI 在会话组件内以问题 ID 关联回答草稿。重新进入前台先获取游标再读历史，问题替换或关闭时退出表单。当前 HAP 的临时签名只供离线验证，不能作为正式分发包。

### 回合进度

Android TurnProgress 和 iOS TurnProgressView 从 history 读取归一化数据，按完成数、状态文字和分段条显示当前计划，展开可见步骤、优先级和工具结果。客户端不把活动摘要当成命令或审批。没有进度的旧回合不生成卡片。显示任务等待回答和待审批时保留原始运行状态，停止命令仍能操作准确的任务。

ArkUI ProgressPanel 在回合标识下保存展开选择，进度变化触发该行更新。等待回答、审批、未确认的状态独立显示。实服测试只验证 ArkTS 数据逻辑，真机布局、触控和无障碍仍待核对。

iOS 原生回归图示可查看[工作区](https://github.com/NEO-ASTER-AI/Aster-iOS/blob/main/docs/screens/ios-board.png)、[Agent 管理](https://github.com/NEO-ASTER-AI/Aster-iOS/blob/main/docs/screens/ios-agents.png)、[本轮补充回执](https://github.com/NEO-ASTER-AI/Aster-iOS/blob/main/docs/screens/ios-steering.png)。来自隔离的 iPhone 模拟器，截图中进程按测试配置运行。
