# 技术选型

- Rust 2024，Cargo workspace，开发环境 rustc/cargo 1.100.0。Tokio 提供异步进程、计时、调度和网络。文件独占锁限制单个数据库的执行者。
- Serde 定义 v1 模型，Axum 暴露 HTTP JSON API，Reqwest 连接本机与 HTTPS。事件长轮询支持有界分页和断线追赶。双向交互另评估 WebSocket 和 QUIC。
- SQLite + rusqlite 的事务覆盖状态和事件。阻塞线程池执行数据库操作，WAL 配合外键。TOML 保存配置。独立 Server 的凭据由部署环境提供；Desktop 自管主机在用户数据目录生成 `host.token`，Unix 权限为 0600，不写入 Desktop 偏好。Agent 子进程会移除 Aster 主令牌及 Relay 令牌环境变量。tracing 输出结构化字段。
- CPUI 0.5.0 仅进入 Desktop。Git CLI 可复用用户配置，写入前需审批。PTY 使用 portable-pty。中继内外层连接使用 tokio-rustls，内层在设备与 Server 之间终止。
- 桌面分发仅采用 cargo-packager，移动端各自使用原生 SDK。依赖许可证以锁文件解析的图为准。

- MCP stdio 使用 jsonschema 0.68.0，关闭默认的网络和文件引用解析器。产物以 csv 读取表格，ring PBKDF2 校验产物分享口令。
- 独立的 aster-update 用 reqwest 流式读取 HTTPS，ring 验证 Ed25519 和 SHA-256，semver 比较稳定版，tempfile 将校验通过的文件放到指定目录。
- aster-context 用 image 0.25 的 PNG 与 JPEG 解码器验证像素及分配限制，禁用无关格式。Server 限两路并行解码，避免占住数据库写锁。regex 检查常见敏感文本形态，不能完整识别所有凭据。

Streamable HTTP 复用工作区 reqwest 0.12 的 rustls 客户端与 base64 0.22。使用有界 SSE 行解析和 JSON-RPC ID 关联，审批快照用 sha2 校验完整声明。macOS 桌面验收统一在可用的 macos-26-intel 运行器上执行（macos-26 ARM 标签在当前仓库排队无运行器会被取消），iOS 验收在独立 Aster-iOS 仓库运行。Intel 任务还会用 scripts/package-apple-silicon.sh 交叉构建 arm64，验证 Mach-O 架构、应用包、DMG 和最低版本，并以 desktop-aarch64-apple-darwin（dist/*.dmg）进入标签发布收集；交叉产物不作为原生 ARM 测试运行证据。
