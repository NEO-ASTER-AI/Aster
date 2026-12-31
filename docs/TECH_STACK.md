# 技术选型

- Rust 2024，Cargo workspace，开发环境 rustc/cargo 1.100.0。Tokio 提供异步进程、计时、调度和网络。文件独占锁限制单个数据库的执行者。
- Serde 定义 v1 模型，Axum 暴露 HTTP JSON API，Reqwest 连接本机与 HTTPS。事件长轮询支持有界分页和断线追赶。双向交互另评估 WebSocket 和 QUIC。
- SQLite + rusqlite 的事务覆盖状态和事件。阻塞线程池执行数据库操作，WAL 配合外键。TOML 保存配置。独立 Server 的凭据由部署环境提供；Desktop 自管主机在用户数据目录生成 `host.token`，Unix 权限为 0600，不写入 Desktop 偏好。Agent 子进程会移除 Aster 主令牌及 Relay 令牌环境变量。tracing 输出结构化字段。
- CPUI 0.4.3 仅进入 Desktop。Git CLI 可复用用户配置，写入前需审批。PTY 使用 portable-pty。中继内外层连接使用 tokio-rustls，内层在设备与 Server 之间终止。
- 桌面分发仅采用 cargo-packager，移动端各自使用原生 SDK。依赖许可证以锁文件解析的图为准。

- MCP stdio 使用 jsonschema 0.68.0，关闭默认的网络和文件引用解析器。产物以 csv 读取表格，ring PBKDF2 校验产物分享口令。
- 独立的 aster-update 用 reqwest 流式读取 HTTPS，ring 验证 Ed25519 和 SHA-256，semver 比较稳定版，tempfile 将校验通过的文件放到指定目录。
- aster-context 用 image 0.25 的 PNG 与 JPEG 解码器验证像素及分配限制，禁用无关格式。Server 限两路并行解码，避免占住数据库写锁。regex 检查常见敏感文本形态，不能完整识别所有凭据。

Streamable HTTP 复用工作区 reqwest 0.12 的 rustls 客户端与 base64 0.22。使用有界 SSE 行解析和 JSON-RPC ID 关联，审批快照用 sha2 校验完整声明。托管 macOS ARM64 运行器出现容量取消后，按 [GitHub 标准运行器](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)将 Intel 桌面分配到 macos-26-intel，ARM64 桌面使用 macos-26；iOS 验收已迁至独立 Aster-iOS 仓库，不在本仓 CI 运行。Intel 任务还会以原生 Apple 工具链交叉构建 arm64，分别验证 Mach-O 架构、安装包和最低版本。交叉构建包独立归档，不进入标签发布收集器，原生 ARM 测试单独保留。
