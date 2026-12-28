# 技术选型

- Rust 2024，Cargo workspace，开发环境 rustc/cargo 1.100.0。Tokio 提供异步进程、计时、调度和网络。文件独占锁限制单个数据库的执行者。
- Serde 定义 v1 模型，Axum 暴露 HTTP JSON API，Reqwest 连接本机与 HTTPS。事件长轮询支持有界分页和断线追赶。双向交互另评估 WebSocket 和 QUIC。
- SQLite + rusqlite 的事务覆盖状态和事件。阻塞线程池执行数据库操作，WAL 配合外键。TOML 保存配置，凭据从部署环境提供。tracing 输出结构化字段。
- CPUI 0.4.3 仅进入 Desktop。Git CLI 可复用用户配置，写入前需审批。PTY 评估 portable-pty。端到端传输优先采用现成双向认证 TLS 库。
- 桌面分发仅采用 cargo-packager，移动端各自使用原生 SDK。依赖许可证以锁文件解析的图为准。
