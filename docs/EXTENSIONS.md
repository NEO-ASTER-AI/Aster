# 技能、自动化和工具

在 Server TOML 中添加本地技能。每次更改指令时递增版本，管理员在工作室查看新指令后手动安装或升级。安装写入数据库，不自动执行。调用使用已安装版本，{{input}} 将替换为用户输入，提交后按选定会话的 Agent 权限运行。

```toml
[[skills]]
name = "review"
description = "检查当前修改"
instructions = "请检查当前修改，关注 {{input}}"
version = 1
```

## 工具

只为可信本地程序配置 `[mcp.<name>]`。program 是可执行文件绝对路径，args 是参数数组，cwd 是现有目录绝对路径。进程权限与 Server 相同，启动时清空继承环境，只传递系统路径、语言与临时目录变量。工具发现也会启动进程。服务端配置不会通过目录下发。不要在参数或工具输入中传递秘密，审批详情和结果会持久化。

参照 MCP 2025-11-25 的[初始化](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle)、[传输](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports)与[工具](https://modelcontextprotocol.io/specification/2025-11-25/server/tools)。每次操作独立建立 stdio 连接，最多 4 个并发连接，20 秒超时，最多 16 页和 256 个工具。禁用 JSON Schema 文件与网络解析器。审查者通过 servers、tools、invoke 请求工具，批准后再次发现并比较名称、描述、输入约束。结果使用 result 和审批 ID 读取。Server 重启会中断未完成的工具审批，需人工核对后重新发起。

## 自动化

管理员创建固定指令与会话绑定的任务。间隔为 0 时仅手动或 Webhook 触发，其余为 60 至 31536000 秒。停用不会中断已入队任务。归档会话会停用绑定任务并撤销 Webhook。服务启动时合并已错过的周期，有未结束的运行时跳过新周期。固定间隔不做本地夏令时修正。

`POST /v1/hook` 只接受独立 Webhook Bearer 密钥与 JSON 请求体 `{"request_id":"小写标准 UUID"}`。请求体不能传入提示词或命令。相同任务和请求 ID 返回原任务编号。每个密钥每分钟最多一次新的触发，生产部署仍应使用代理限流和 HTTPS。撤销后立即拒绝后续请求。数据库只保存密钥摘要。下游 Agent 会按 Server 配置运行，创建前应审查自动化指令及项目权限。
