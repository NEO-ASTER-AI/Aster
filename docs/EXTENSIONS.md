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

在 Server 中为受信的本地程序配置 `[mcp.<name>]`。program 是可执行文件绝对路径，args 是参数数组，cwd 是现有目录绝对路径。进程权限与 Server 相同，启动时清空继承环境，只传递系统路径、语言与临时目录变量。工具发现也会启动进程。服务端配置不会通过目录下发。不要在参数或工具输入中传递秘密，审批详情和结果会持久化。

本地 stdio 还允许协商 2024-11-05，此版本不用于 HTTP。参照 MCP 2025-11-25 的[初始化](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle)、[传输](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports)与[工具](https://modelcontextprotocol.io/specification/2025-11-25/server/tools)。每次操作独立建立连接，最多 4 个并发连接，超过并发上限会直接失败；单次超时 20 秒，最多 16 页和 256 个工具。禁用 JSON Schema 文件与网络解析器。拥有审批权限的设备通过 services、tools、invoke 查看服务、发现工具和申请调用，旧版 servers 继续返回名称列表。批准后在新连接上再次发现并比较版本和完整工具定义，包括描述、注解与输入输出约束。结果使用 result 和审批 ID 读取。Server 重启会中断未完成的工具审批，需人工核对后重新发起。

### Streamable HTTP

在 Server 的 TOML 中添加受信的目标。下例中的主机与路径需要换成实际服务。默认使用 rustls 的公开 Web PKI 根证书集合。私有 CA 可用 `ca_file` 单独指定，此连接将只信任该 CA。可选的 Bearer 凭据每次建连重新读取，支持在主机上安全替换。Unix 上的凭据文件仅限所有者访问，Windows 需由部署者配置私有 ACL。两个文件必须是普通文件的绝对路径，ca_file 上限 64 KiB，bearer_file 上限 8 KiB，均拒绝符号链接和空文件；Unix bearer_file 还要求其它用户无权限位。除请求头名称外，工具参数 JSON 也会进入审批详情。

```toml
[mcp.review]
url = "https://mcp.example.org/v1/mcp"
protocol = "2026-07-28"
# ca_file = "/etc/aster/ca.pem"
# bearer_file = "/run/credentials/aster/review"
```

- 默认协议 `2025-11-25` 使用初始化握手，HTTP 向后兼容 2025-06-18 与 2025-03-26。根据协商结果发送协议版本和可选 Session ID，结束时请求删除已分配的会话。旧版独立 SSE 地址没有接入。
- 选择 `2026-07-28` 时，按[无状态版本协商](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning)调用 `server/discover`，每次请求携带元数据。HTTP 会镜像方法、工具名和显式标注的参数，规则见 [Streamable HTTP](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http)。仅允许静态对象属性路径，最多 32 个参数头，合计不超过 8 KiB。无效声明的工具不会出现在目录中。审批显示请求头名称，值可能被代理记录。
- 支持 JSON 回复与分块 SSE。单帧最多 1 MiB，每次操作总接收预算 4 MiB。调用中断、会话过期或结果不符合输出约束时，结果会标为失败。远端操作仍有可能已生效，请先核对远端状态再决定是否重新发起。
- 客户端只能通过配置名选择目标。URL 必须是 HTTPS，字面回环 IP 可用于本地 HTTP。禁用重定向、环境代理、查询串、URL 口令和自动重试。服务列表只向有审批权限的用户返回名称、连接方式、源地址、协议与凭据配置状态。该版本使用预置凭据，OAuth 授权流程另行追踪。

### 工作室操作

进入工作室的 MCP 页，点击「发现工具」。简单参数可直接填写，嵌套结构使用 JSON。提交后在当前会话核对目标和参数，批准或拒绝。完成后返回工具页，选择「读取结果」。结果窗口以纯文本显示，超长内容可复制完整版本。

|选择服务与录入参数|核对发送目标|读取当前审批的结果|
|---|---|---|
|![工具表单](screens/mcp-tools.png)|![工具审批](screens/mcp-approval.png)|![结果窗口](screens/mcp-result.png)|

## 自动化

管理员创建固定指令与会话绑定的任务。间隔为 0 时仅手动或 Webhook 触发，其余为 60 至 31536000 秒。停用不会中断已入队任务。归档会话会停用绑定任务并撤销 Webhook。服务启动时合并已错过的周期，有未结束的运行时跳过新周期。固定间隔不做本地夏令时修正。

`POST /v1/hook` 只接受独立 Webhook Bearer 密钥与 JSON 请求体 `{"request_id":"小写标准 UUID"}`。请求体不能传入提示词或命令。相同任务和请求 ID 返回原任务编号。每个密钥每分钟最多一次新的触发，重复 request_id 在限流更新前直接返回原任务。生产部署仍应使用代理限流和 HTTPS。撤销后立即拒绝后续请求。数据库只保存密钥摘要。下游 Agent 会按 Server 配置运行，创建前应审查自动化指令及项目权限。
