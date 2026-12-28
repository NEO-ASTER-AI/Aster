# 变更记录

## 0.1.0 开发中 · 2026-12-28

- 新增 Server、CPUI Desktop 和 Relay 三个独立程序，提供 v1 JSON 请求、SQLite 会话、受控 CLI 和基础 ACP、事件追赶、取消与审批。
- 新增手动证书登记、双层 TLS 出站中继、Linux 服务配置与容器构建。
- 新增上游功能入口索引、自动化测试、CI 与桌面打包配置。
- Android 与 iOS 原生客户端接入远端会话、审批和消息请求。
- 新增 HarmonyOS ArkUI 客户端和 Stage 配置，隔离 Rust 工作区与原生工程，Android 调试包已构建。

- 新增受限文件浏览、Git 只读操作、PTY 与终端回放、CPUI 工作区以及 Relay 健康检查和连接指标。
- 新增 Claude、Codex、Gemini ACP 入口发现，以及 ACP 工作区内绝对路径读取、按行读取和审批写入。
- 新增管理员设备证书登记、六位短码确认、失败过期、证书指纹账本和新连接实时撤销。
- 新增 SQLite v2 迁移、文件原内容校验、异步单次审批、并发修改拒绝、原子替换和 CPUI 文本编辑审批界面。
