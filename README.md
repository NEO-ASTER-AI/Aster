# Aster

Rust 工作区，当前版本 0.1.0 开发中。Server 独立持有数据和任务，CPUI Desktop 通过 HTTP/HTTPS 访问它，Relay 提供可选的出站隧道。现有范围和验收缺口见 [矩阵](docs/FEATURE_MATRIX.md) 和 [测试记录](docs/TESTING.md)。

## Linux 快速启动

需要 Rust 1.100.0、C 工具链和一个已配置的 CLI 或 ACP Agent。以下示例用本机已登录的 Codex CLI，在当前 Git 工作区只读运行。服务和桌面使用同一终端导出的随机令牌。配置中的数据路径和 Agent 路径应使用绝对路径。

~~~sh
cargo build --locked --release --workspace
umask 077
mkdir -p data
export ASTER_TOKEN="$(openssl rand -hex 32)"
cat > data/server.toml <<EOF
listen = "127.0.0.1:8787"
database = "$PWD/data/server.sqlite"
parallel = 2
[agents.codex]
program = "$(command -v codex)"
args = ["exec", "--json", "--sandbox", "read-only"]
protocol = "codex"
provider = "OpenAI"
cwd = "$PWD"
timeout_secs = 600
EOF
target/release/aster-server data/server.toml &
curl --retry 4 --retry-connrefused http://127.0.0.1:8787/healthz
target/release/aster-desktop
~~~

Desktop 点击「新建会话」，选择 Agent，输入会话标题后创建，再用 Ctrl/⌘ + Enter 发送消息。未设置令牌时可从连接页登录，也可使用配对链接。也可用 `[discovery]` 的 `cwd` 和 `agents = ["claude", "codex", "gemini"]` 自动发现已安装的 ACP 入口。使用 `codex-app` 连接 [Codex 双向服务](docs/PROTOCOLS.md#codex-app-server-v2--s86s88)。选择 `codex-cli` 或 `claude-cli` 可启用[原生 CLI 驱动](docs/PROTOCOLS.md#原生-cli-发现)。显式 Agent 配置优先。远端设 ASTER_URL 为 HTTPS 源地址或 [OpenSSH 主机别名](docs/REMOTE_ARCHITECTURE.md)（如 ssh://dev:8787）。证书中继还需 ASTER_CA 和 ASTER_IDENTITY。后台常驻用 [systemd 或 Docker](docs/SERVER_DAEMON.md)。[开发](docs/DEVELOPMENT.md) · [协议](docs/PROTOCOLS.md) · [配对](docs/DEVICE_PAIRING.md) · [路线图](docs/ROADMAP.md)

## 可选工作区权限

按 Agent 名配置 [access.codex]。启用 read_files = true 后 Desktop 显示「文件」，write_files = true 后允许提交带原内容校验和单次审批的文本编辑，git = true 后显示 Git。工作根为 Agent 的 cwd。显式配置 shell = "/bin/sh" 将向持有令牌的用户开放服务账号的交互式终端，终端输出写入数据库。独立控制三项能力，默认全部关闭。[权限边界](docs/SECURITY.md)

## 独立原生客户端

Android、iOS、HarmonyOS 已拆分为独立仓库，各自维护原生工程、CI、测试和签名流程：[Aster-Android](https://github.com/NEO-ASTER-AI/Aster-Android) · [Aster-iOS](https://github.com/NEO-ASTER-AI/Aster-iOS) · [Aster-HarmonyOS](https://github.com/NEO-ASTER-AI/Aster-HarmonyOS)。跨端状态见[平台矩阵](docs/CROSS_PLATFORM_MATRIX.md)。

## 工作室

从桌面侧栏打开工作室，可编辑工作流、检查审批与运行记录、保存和分享文档，或管理[技能、自动化与 MCP](docs/EXTENSIONS.md)。原生客户端连接、配对方式与未验证的功能见[移动端说明](docs/MOBILE_ARCHITECTURE.md)。

## 在任务中引用文件和记忆

桌面输入区点加号可以选择本机文件，单面板也可拖入。服务器文件可从「文件」页点引用。记忆库支持按次选用会话、项目或服务器范围的记录。点引用项可以检查和移除，Ctrl/⌘ + Enter 发送。回复可能复述材料，不要在共享会话提交凭据。[范围和限制](docs/PROTOCOLS.md) · [登录页](docs/screens/welcome.png) · [桌面分屏](docs/screens/dual-dark.png)
