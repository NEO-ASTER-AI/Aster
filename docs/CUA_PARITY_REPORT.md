# Kettu 逐页 Computer Use 实操证据与三方差距核对（本轮）

> 本文只记录本轮亲自在隔离 Linux 桌面里通过 Computer Use 驱动真实点击、键盘输入、快捷键操作并经无障碍树（AT-SPI）、截图或 OCR 断言的 Kettu 页面与控件。源码核对结论单独注明，不与实操混淆；平台/硬件/真实供应商边界单独列出，不把空态或离线页说成完整验收。

## 1. 实操环境与方法

- **参考产品**：Kettu 桌面 AppImage v0.2.1（运行挂载目录 `/tmp/.mount_Kettu-W57GzN`，源码基线 `2edaff527c59bb3c76ccf9e5243e60f9c41453ce`）。Nimbeam 源码基线为 `8b86e1d`（0.0.4），用于功能对照源码阅读；本轮 Kettu 界面结论均来自本机真实运行。
- **隔离方式**：每套实验台放在 `unshare -nm` 的私有 mount/network namespace 中，启动独立 `Xvfb`（`:279`、`:281`）、`dbus-run-session`、私有 AT-SPI 总线、`jwm` 窗口管理器、隔离 `HOME`/`XDG_CONFIG_HOME`/`--user-data-dir`，并加 `--no-sandbox --disable-gpu --lang=zh-CN --password-store=basic`。不操作用户正在桌面使用的 Kettu 主实例，不读取或修改用户真实会话与配置。
- **Computer Use 工具**：直接调用 Kettu 自带的 `cua-driver`（`serve --socket <隔离socket> --no-overlay`）的 `list_windows` / `get_window_state`（AT-SPI 元素树）/ `type_text`，配合 `XTest` 真实键鼠事件（点击、悬停、滚轮、组合键）和 `tesseract` OCR 验证非无障碍文本（终端字符网格、产物正文、暂存回填文本）。
- **后端数据环境**：实验台内置本地 HTTP 文件服务（`127.0.0.1:17952`，目录为隔离 `home/lab` Git 仓库）与 OpenAI 兼容 SSE 假模型服务（`Local Fixture Model`，支持返回文本、Markdown 表格、工具调用、写入、提问与审批场景）。因此工具循环、流式回复、侧聊、工作流步骤失败/卡住的界面是真实后端事件驱动的，不是静态 mock 页面。
- **断言纪律**：每个设置分类均执行“点击左栏分类 → 断言页内标题 → 开关翻转并恢复原值（含单选按钮组按组快照恢复）→ 菜单/下拉打开读取选项后 Escape 关闭 → 二级弹窗先截图再安全取消 → 子页/深链进入后返回 → 滚到底部复测”。每次动作前校验当前最顶层弹层归属；AT-SPI 的 `alert`（Radix AlertDialog）、模态打开时底层树被裁剪、`menu item` 角色的启动台卡片、`combo box` 角色的输入框都已在实操中核对并处理。
- **持久证据**：代表性 30 张原始截图与来源映射归档在 [screens/kettu-cua](screens/kettu-cua/)（见 `manifest.json`）。全部原始 JSON/PNG/日志保留在本地 `Aster/target/night/`（`kettu-settings-25-combined.json`、`kettu-settings-final/`、`kettu-settings-tail/`、`kettu-pages/`、`kettu-onboard/`）。`target/night/` 属于构建目录，不作为 Git 长期资产。

## 2. Kettu 设置 25/25 分类真实交互结果

以下 25 项全部在隔离 Kettu 中真实打开、操作并全部通过严格检查（`kettu-settings-25-combined.json` 中 `ok=True` 为 25/25）。开关测试均恢复默认值；出现子页或跳转到主窗口市场页的深链时均返回后复核。

| 序号 | 分类 | 实测页内首个标题 | 本轮实际操作 | 关键实测事实（来自界面与源码） |
|---:|---|---|---|---|
| 0 | 通用 | 通用 / 语言 | 2 个开关翻转并恢复；2 个下拉（语言、关闭窗口时）打开读选项并 Escape | 语言下拉含 `跟随系统（English）/ English / 简体中文`；启动组含开机自启动、启动时恢复上次会话（默认开）、更新后自动继续会话；窗口组含置顶、关闭窗口时（默认退出 Kettu）、退出前先询问 |
| 1 | 外观 | 外观 / 主题 | 6 个开关翻转恢复；2 个单选切换恢复；点击 `主题: Kettu` 深链到市场→外观后恢复 | 主题入口 `主题: Kettu` 不在弹窗内换页，而是关闭设置并跳到主窗口 `市场` 的 `外观` 标签；另有节能、背景动效、代码连字、快速模式等 |
| 2 | 布局 | 布局 / 侧边栏 | 6 个开关翻转恢复；单选切换；滚动到底部验证页面与工具栏显隐 | 经典/活动栏预览单选；多电脑平铺/按电脑；悬停显示、自动跟随当前会话、显示最近活动时间（默认开）、关闭最后标签收起侧栏（默认关）；侧边栏页面显隐（总览/产物/定时任务/市场/用量，注明“隐藏后仍能从搜索打开”）+ `恢复默认`；工具栏左右按钮显隐（侧边栏开关始终显示） |
| 3 | 对话 | 对话 / 输入框 | 7 个开关翻转恢复；2 个单选切换；菜单打开 Escape | 输入框（打断回填、发送键、运行中发送）、指标显示（上下文用量、模型配额、缓存命中率）、思考翻译、回合后折叠中间步骤、大纲总结等；Kettu 的 `conversation-width`（标准/宽版）在本页显示组 |
| 4 | 通知 | 通知 / 提醒我 | 7 个开关翻转恢复；菜单选项读取；底部停留时间下拉核对 | 顶部预览卡带 `发送测试通知` 与文案“仅在 Kettu 不在前台时发系统通知；在前台时于窗口内提示”；事件开关：需要授权（默认开）、本轮对话已完成（默认开）、定时任务运行、错误、子会话（默认关）、Bot 工作会话（默认关）、Kettu 更新、套餐额度、插件；另有 Prompt Cache 命中下降/过期提醒、应用内提示停留时间（6 秒默认/15/30/手动）与提示音 |
| 5 | 快捷键 | 快捷键 / 全局 | 滚动列表；8 个快捷键项进入子页/录制态并返回 | 分组为全局、应用内（可过滤速查）；`在会话中查找` 实际绑定为 `Ctrl+F`（后续会话页实测一致） |
| 6 | 浏览器 | 浏览器 / 浏览器引擎 | 开关翻转恢复；单选；打开 `带来登录…` 三步向导弹窗并安全关闭 | 默认浏览器三段 `Kettu 内置 / 桌面扩展 / Chrome 直连`；`从其他浏览器带来登录` 打开“第 1 步，共 3 步：选浏览器”向导弹窗（Google Chrome 钥匙串说明、改用桌面扩展/Chrome 直连引导）；链接打开方式 `Google Chrome / 会话浏览器 / 每次询问`；`首次打开站点前先询问` 开关；`清除…` 弹 `清除浏览数据？` 确认框（取消后无数据变更） |
| 7 | 账号 | 账号 / Kettu 云服务 | 2 个开关翻转恢复；页面按钮与云分组核对 | Kettu 账号登录/云服务/云同步入口，与 Aster 的主机直连授权模型不同 |
| 8 | 电脑 | 电脑 / 电脑 · 1 | 单选切换；2 个弹窗打开并安全关闭 | 本机详情卡、电脑名称与工作区/主机管理入口 |
| 9 | 智能体 | 智能体 / 这台电脑上的 · 1 | 开关翻转恢复；2 个菜单读取选项；3 个子页进出 | 智能体实例列表与 `添加` 流程子页、详情配置页（本轮首启后的 `Pi 需要配置模型服务商` 也直达该 Pi 设置页的厂商与模型区） |
| 10 | 角色 | 角色 / 自定义角色 · 0 | 3 个角色子页进出（含新建/编辑页） | 自定义角色 hero、模板与角色编辑器（Markdown/frontmatter 文件） |
| 11 | Harness | Harness / 已安装 · 1 | 页内过滤/滚动与详情检查 | 已安装与未安装分组、更新检查、Harness 详情页 |
| 12 | 模型服务商 | 模型服务商 / 合作伙伴 · 赞助区 | 4 个弹窗打开并安全关闭；详情子页进入返回 | 服务商列表、余额/状态、添加与详情配置弹窗；顶部含赞助合作位 |
| 13 | 记忆 | 记忆 / 全局 | 2 个开关（记忆总开关等）翻转恢复；2 个记忆子页进出 | 全局/项目/Bot 分层记忆列表、启用开关与默认后端设置 |
| 14 | 工作流 | 工作流 / 使用工作流 | 4 个开关翻转恢复；1 个菜单读取；4 个工作流子页进出 | `使用工作流` 总开关、建议、最大步数、默认步骤 Agent 与模型池设置 |
| 15 | Bot | Bot / 工作会话 | 2 个开关翻转恢复；2 个 Bot 子页进出 | 全局 Bot 工作会话并发、handoff、自动归档设置，与单个 Bot 的 14 页设置分开 |
| 16 | 开发工具 | 开发工具 / Git 与 GitHub | 开关翻转恢复；1 个下拉菜单读取；2 个子页/路径浏览（原生 `打开项目` GTK 窗口）进出 | Git/gh 工具、后台 fetch、工作树根目录、终端 shell 与 Ctrl+C/V 行为；原生 GTK 目录选择窗口在测试结束后被正确关闭 |
| 17 | 产物 | 产物 / 文档 | 开关翻转恢复；页内设置项与滚动核对 | 文档写入项目 Markdown 文件开关与产物页面权限/分享设置 |
| 18 | 远程控制 | 远程控制 / 连接拓扑 | 总开关核对（未开启远程访问）；2 个弹窗打开并安全关闭 | 拓扑卡片、设备/中继/直连/端口隧道/文件收件箱分组；关闭时显示“远程访问关着，没有设备能连进来” |
| 19 | SSH 服务器 | SSH 服务器 | 开关与 1 个详情弹窗打开并安全关闭 | SSH vault 主开关、服务器列表工作台与审计入口 |
| 20 | 权限 | 权限 / Computer use | 开关翻转恢复；1 个权限子页进出 | 严格权限、Computer use 允许/屏蔽应用、始终允许网站/设备/项目配置等子页 |
| 21 | 存储 | 存储 / 会话 | 3 个开关翻转恢复；2 个下拉菜单读取；3 个存储子页进出（含已归档会话） | 已归档会话子页（预筛选项目、`按时间/按项目` 分组、悬停 `恢复`/`删除…`）；自定义无项目会话根目录、数据目录与存储扫描清理 |
| 22 | 高级 | 高级 / 网络 | 2 个开关翻转恢复；2 个弹窗打开取消；3 个子页进出 | 全局代理、硬件加速、报告问题/日志文件夹/调试录制与重启应用 |
| 23 | 更新 | 更新 / 智能体 Harness | 更新总览与偏好子页进出 | Fleet Harness 更新卡片、更新通道/自动更新方式/下载源 |
| 24 | 关于 | 关于 / 联系我们 | 关于页与页内链接/子项进出 | 版本、系统、联系与问题反馈入口 |

## 3. 非设置页面与隐藏入口实操结果

| 页面/区域 | 本轮真实操作（点击、键盘、输入、OCR） | 实测观察到的结构与交互细节 | 证据图（`docs/screens/kettu-cua/`） |
|---|---|---|---|
| 首启 Onboarding 全流程（空 profile 冷启动） | 启动到英文 `Welcome to Kettu` → 点 `Language` → 选 `简体中文` → 点 `开始` → 分别点选 `使用 Kettu 账号` 与 `本地` 卡 → 进 `登录 Kettu` 分支后 `返回` → 走 `本地` 分支进 `你的智能体准备好了` → 点 `开始使用 Kettu` | 语言下拉含跟随系统/English/简体中文，选择后界面立即切中文；未选模式卡时 `继续` 禁用；账号登录页标 `第 3 步，共 4 步`（邮箱/GitHub/Google/Apple 说明，`在浏览器中继续` 与 `稍后登录`），本地分支第 3 步标 `共 3 步`（总步数随分支动态变化）；本地检测出 PATH 中的 Pi，并诚实显示 `已退出 · 登录后使用` 而非伪造已登录；完成后落到 `你好，我是 Kettu` | `onboarding-welcome-zh.png`、`onboarding-account-login.png`、`onboarding-local-agents-ready.png` |
| 首启后配置引导 | 点击侧栏 `Pi 需要配置模型服务商` | 不是普通提示文字，而是直达设置模态内 Pi 智能体详情页：`Pi 改名`、`厂商`（`模型服务商 打开后，它的模型就出现在 Pi 的模型菜单里`）、`模型` | 原始截图 `target/night/kettu-onboard/post-onboard-provider-setup.png` |
| 首页草稿与 Composer | 新建会话；点 `+` 打开菜单；点模型胶囊；点 `会话在哪里工作` 与灰托盘项目/分支按钮；切换 `工作流` 与 `对话`；输入草稿、按 `Alt+Shift+S` 暂存、点暂存项恢复、清空并清理测试暂存 | 问候语（如 `晚上好`）+ 居中 `描述一个任务…` + 灰托盘（本机/项目/分支与右侧 `对话|工作流` 分段）+ `接着上次继续`；草稿非空时侧栏出现 `草稿` 徽标，输入文字后发送键变蓝激活；`+` 菜单含 `添加文件或照片… Ctrl+U`、`添加文件夹…`、`添加产物…`、`截取浏览器画面`（未开网页时禁用）、`提及文件 @`、`命令 /`；模型弹层左侧为 Agent 头像列（含底部设置齿轮），右侧为模型列表与底部 `思考强度`（当前 `Low` 可前后切）；工作流模式在卡片上方显示所选蓝图（`Feature Delivery Flow · 3 步`）、`编排`、下方蓝图卡片（`01 Design & Contract 审阅`、`02 Implement & Test 自动`、`03 Cross Code Review 自动` 与 `Needs changes` 虚线回边）与 `开始执行`；暂存按钮 aria-label 会随数量从 `暂存箱` 变为 `已暂存 N 条提示词`，点击暂存条目本身即恢复（OCR 验证输入框精确出现 `CUA stash roundtrip alpha`） | `home-draft-composer.png`、`home-workflow-blueprint.png`、`home-model-effort-popover.png` |
| 总览 | 点侧栏 `总览`；点击筛选 chip（全部/工作流/会话等） | 顶部分段 `总览 | 收件箱`（收件箱带橙色计数）；筛选带计数（如 `全部 3`、`工作流 1`、`会话 2`）；项目分组行内状态与 `更多操作`、批量 `选择` | 原始证据在 `target/night/kettu-pages/b1/` |
| 收件箱 | 顶栏切 `收件箱`；选中等待项；切换已读并恢复；打开详情 `更多`；点 `打开需求` 跳转到需求页 | 左栏 `等你 1` 与带红点行；右侧详情显示 `Design & Contract 出错了`、原因卡 `它的会话没上报就停了`、可选说明输入框 `给这一步智能体的说明（可选）`、按钮 `更多`/`重开此轮次`/`重试` 和 `打开需求 Feature` 链接 | 原始证据 `inbox-before-later.png`（`target/night/`） |
| 需求详情页（Feature，从收件箱 `打开需求` 进入） | 点 `打开需求 Feature` 进详情；点右侧 `步骤详情`/`交付物` 标签；点 `02 Implement & Test` 节点卡 | 这是左侧导航没有独立入口、只能从总览/搜索/收件箱进入的完整页面：正文含 `The task`、`Your step: Design & Contract (step 1 of 3)`、`What you hand in`、`Outcomes`、`Where you work`；步骤蓝图显示 `01 卡住了`、`02 开始时再选`（`换一个智能体`）、`03`；缩放按钮 `缩小/放大/适应窗口`；节点操作 `带着这段输入重新触发此节点`；右侧检视标签 `步骤详情 / 待处理 1 / 交付物`；步骤 02 卡含 `权限模式`、`跨机 / 固定` | `requirement-detail-inspector.png` |
| 会话内消息与弹层 | 打开会话；点击表格、上下文胶囊、本轮用量、分支按钮；点击 `从这里重新编辑`；点 `放回原处` | 上下文弹层真实显示 `已用 0 / 12.8万 tokens，0%`、`剩余 12.8万`、`本会话 26 tokens`、缓存命中信息；**`从这里重新编辑` 没有任何确认弹窗**：点击后该轮立即进入 `↻ 已回退 1 轮` 可放回状态（上方出现 `放回原处` 按钮），该条 prompt（实测 `Local`）立即进入输入框并带光标焦点；另外在空闲线程连按多余 `Esc` 也会触发回退上一轮并出现同样的 `已回退 1 轮` 条 | 原始证据 `reedit-dialog-open.png`（即点击后直接回退回填的截图）、`thread-find-bar.png`（`已回退 1 轮` + `放回原处`） |
| 会话内查找 `Ctrl+F` | 在会话中按 `Ctrl+F`，输入 `Local`，随后 `Esc` 关闭 | 会话顶部居中悬浮查找条：输入框、计数 **`2 / 2`**、上一条/下一条箭头与关闭 `×`；正文**所有命中都内联高亮**（当前命中橙色底、其余黄色底），关闭后不影响轮次（前后轮数不变） | `thread-find-highlight.png` |
| 全局搜索/命令面板 `Ctrl+K` | 按 `Ctrl+K` 打开 `搜索` 弹窗；输入 `demo`；查看分组与 scope | 输入下方 scope 胶囊带**实时各域计数**：`全部 / 会话 1 / Bot 0 / 需求 1 / 工作流 0 / 对话 0 / 产物 0 / 定时任务 0 / 项目 0 / 设置…` 和 `包含已归档` 勾选框；分组显示 `会话`（`Demo conversation`，右侧 `刚刚`）与 `需求`（`Summarize demo Feature Delivery Flow · lab`，右侧 `等你处理`）；底部键位提示 `↑↓ 选择 / ⏎ 打开 / ← 下一个范围` | `palette-scopes-counts.png` |
| 右侧启动台（新标签页） | 点标签栏 `新标签页` 打开启动台；通过 `所有标签页` 下拉在 10 个已开标签间精确切换 | 2 列卡片启动台共 8 张卡（AT-SPI role 为 `menu item`）：`终端 T`、`网页 P`、`侧聊 S`、`文件 已打开`、`Git 已打开`、`产物 已打开`、`请求 R`、`移动设备 D`（快捷键字母或“已打开”徽标在标签中） | 原始证据 `target/night/kettu-pages/b3b2/` |
| 终端 | 打开 `终端` 卡，在终端画面点击后用键盘输入 `echo CUA_TERM_OK` 与 `pwd` 并回车 | 真实 PTY 运行在 `/tmp/.../home/lab`；OCR 读到独立输出行 `CUA_TERM_OK` 与 `pwd` 输出的项目目录路径；终端标签显示为 `bash` | `right-terminal-pty.png` |
| 内置网页浏览器 | 打开 `网页` 卡（空态 `尚未打开页面` 与居中 `输入网址` 框、`Kettu 内置` 引擎下拉），输入 `http://127.0.0.1:17952/README.md` 回车加载 | 内置浏览器经本地 HTTP 服务成功加载并显示 README 文本：`# Aster interaction lab`、`- [x] Read a file`、`- [ ] Check the diff`；加载后顶部工具栏为 `Kettu 内置 v` 引擎选择、后退/前进/刷新、锁图标地址栏、查找与外部打开图标 | `right-browser-local-readme.png` |
| 侧聊 | 打开 `侧聊` 卡，输入 `side cua ping` 并发送，等待回复 | 右侧侧聊面板真实完成一次模型往返：OCR 读到用户气泡 `side cua ping` 与回复 `Local test / I read the sample.` 及表格内容；侧聊会话以 `side cua ping` 为标题出现在 `所有标签页` 中 | 原始证据 `side-reply-received.png`（OCR 断言） |
| 文件面板 | 打开 `文件` 卡，点击 `README.md` 行 | 文件树正常列出项目文件，右侧预览打开 `README.md`，OCR 读出 `Aster interaction lab / Read a file / Check the diff`；标签栏出现 `文件` 与 `main.js` 标签 | 原始证据 `file-preview.png`（OCR 断言） |
| Git 面板与 Diff | 打开 `Git`；查看 Git 汇总卡（`Diff · 5` 等）；打开文件 diff；打开 `更多` 菜单并 Escape | 汇总卡含分支 `main`、未发布改动数、`更新`/`发布仓库`/`创建 PR`/`Diff · 5`；单文件 diff 采用内联红删绿增（`- let total = 3;` 红底、`+ let total = 4;` 绿底）+ `+1 -1` + `1 处改动` 与上下处导航；文件 diff `更多` 菜单有 `上一处改动/下一处改动/打开文件/编码/还原这一处`；状态页 `更多` 菜单含 `储藏当前更改…`、`丢弃全部更改…`（未点击）、`抓取`（离线禁用）、`复制分支名`、`对比全部更改`、单文件 `丢弃更改/打开对比`、`起草提交信息`、`提交`（未暂存时禁用）、`更多提交方式` | `right-git-inline-diff.png` |
| 请求（LLM API 审计面板） | 打开 `请求` 卡；点击 `System prompt 和工具` 展开；点击轮次请求行展开 | **注意 Kettu 的右侧 `请求 R` 不是审批收件箱，而是模型 API 请求审计**：顶部显示 `1 次请求 · 读自 Pi 的会话记录`，统计表 `请求 1 / 输入 20 / 缓存命中 25% / 输出 6 / 推理 0`；可展开 `System prompt 和工具 8 段 · 8644 字 · 8 个工具`（展开后 OCR 看到 `SYSTEM` 分段如 `1 You are a coding assistant...`、`2 <tools>- read: Read file contents...`）；下方 `会话从这里开始` 按轮列出每次请求的时间、输入/输出/缓存百分比与用时 | `right-api-requests-audit.png` |
| 产物面板（右侧）与产物库 | 右侧产物卡切 `本项目` 范围；打开 `cua-temp-document`；点 `版本 2，历史` 展开底部历史抽屉；点 `展开这 2 处改动` 查看逐版本条目；侧栏 `产物` 页搜索空态与 6 起步卡核对 | 右侧产物范围分段为 **`本会话 / 本项目 / 这台电脑 / 全部电脑`**；列表显示 `cua-temp-document v2`、`cua-temp-artifact v1`；产物详情顶部有 `版本 2，历史`（AT-SPI 为 `toggle button`，展开的是**底部内嵌 `历史 2 个版本` 抽屉**而非下拉菜单）和 `查看` 下拉、批注与编辑图标、底部排版工具条；抽屉内 `你的修改 当前 v1–v2` 可展开为逐版本条目（`你 当前 v2 · 5 小时前 改了 1 个文件 · index.html`、`你 v1 · 5 小时前`），底部写明“恢复会把之前的版本再写成最新的一版，中间的都还在”；侧栏产物库 6 起步卡为 `文档/幻灯片/表格/图/网页/画布`（含 `图`），筛选 tab 含 `页面` 命名；搜索无结果时显示 `2 个产物里有 0 个匹配“…”` 与 `没有匹配的产物`；工具栏有 `导入文件或文件夹` | `artifact-version-history-drawer.png` |
| 定时任务（列表、编辑、五模式、真实运行与运行记录、删除） | 新建任务填提示词；逐个点击 `一次/每隔/每天/每周/Cron` 单选；输入非法时间再取消；填合法提示词直接创建；点 `立即运行`；查看运行记录与完成 toast；删除测试任务并验证消失 | 编辑页分 `任务`（提示词 Markdown + 实时字数/行数与 `预览`、`项目`、`智能体和模型`）、`计划`（五种 `radio button` 模式：`一次/每隔/每天/每周/Cron`；每周有星期多选，Cron 有五字段逐列注释 `0 分钟 / 9 小时 / * 日期中的日 / * 月份 / 1-5 星期几` 和语法说明，始终有实时 `接下来三次` 日期列表与夏令时说明）、`权限`（`只读/编辑项目` 等，往下还有目录授权、`会话权限模式`、是否允许 `start_session` 派生子会话）；非法时间显示红框与 `时间：请输入 24 小时制时间，例如 8:00、08:00 或 0800` 并使 `创建定时任务` 禁用；已保存详情还有 `由 Bot 来做` 下拉（默认 `不用 Bot`）、`复制` 按钮和启停开关；右侧常驻 `运行记录` 面板：`立即运行` 后顶部弹出带 `打开` 按钮的完成 toast，运行记录出现 `下次` 计划行和绿色完成行 `今天 20:30 立即运行 · 0 秒` + 输出预览 `Local test`；测试任务随后删除干净 | `routine-run-history-real.png` |
| 市场（8 个顶部 tab、目录隐私、离线降级、已安装开关、`+ 添加` 三来源对话框） | 逐个点击 `发现 / MCP 服务器 / 技能 / 工作流 / 插件 / 外观 / 卡片 / 已安装`；在 `发现` 点 `打开` 开启公共目录（隔离网络无外网）；在 `已安装` 切换 2 个能力组开关并恢复；点 `+ 添加`，在对话框内分别切 `GitHub`（输入不存在仓库点 `查看`）、`文件夹或文件`、`MCP 服务器` | `发现` 默认显示隐私提示卡 `本地模式下，Kettu 的目录是关着的`（`打开后只读取公开目录，不会发送你和项目的任何信息。`）+ `打开`；开启目录后无外网环境顶部显示黄条 **`连不上市场 / 装好的东西照常能用。` + `重试`**，下方缓存的赞助/合作位与入口仍正常渲染（离线降级真实可用）；`已安装` 显示已装工作流 `Feature Delivery Flow` 与 15 个能力组开关（`产物/会话/浏览器/终端/手机和模拟器/定时任务/Bot` 等，带“开关 XX 能力组”无障碍名，翻转并恢复均成功）；`+ 添加` 打开三来源统一对话框（`GitHub` 默认 `owner/repo` + `查看`，触发后给出具体错误 **`连不上 GitHub：找不到域名 codeload.github.com。没有使用代理。`**；`文件夹或文件` 提供 `选文件夹`、`选文件` 按钮；`MCP 服务器` 是单个 `地址或命令` 输入（占位 `https://example.com/mcp 或 npx my-server`）+ `名字` + `密钥 可不填`（带 `显示密码` 眼睛切换与 `密钥存在钥匙串里，智能体看不到。` 说明），取消关闭干净） | `market-add-dialog-github.png`、`market-add-dialog-mcp.png`、`market-installed-tab.png` |
| 用量 | 切 `今天` 与 `7 天` 区间；切换来源 `日志 + Kettu` → `仅 Kettu` → 恢复；打开 `选择时间范围` 日历弹窗；点模型筛选 chip；滚动底部 | 顶部 KPI 卡 `Token 406`、`请求数 16`、`估算费用 —`（明确写“用到的模型都没有价格”，不显示 0）；右侧有 `套餐额度` 卡（`没有套餐账号`）；区间是 `radio button`（`今天/7 天/30 天/90 天/1 年/全部`），点 `7 天` 后图表从 `每小时用量` 变为 `每日用量` 并显示 `明细`；日历弹窗提供预设 `昨天/本周/上周/本月/上个月/今年/自定义`、双月日历、`取消/应用`；下方有 12 个月活动热力图、按小时分布、模型占比表（`local-model 406 无价格 100%`）与可点击的 `按 local-model 筛选用量` | `usage-custom-range-and-kpis.png` |
| 项目设置（5 tab） | `lab 的更多操作` → `项目设置…` → 逐个点 `通用 / 文件夹 1 / 技能 / MCP 服务器 / 工作树`；文件夹打开 `添加文件夹` 菜单；工作树点 `{type} 改动类型` 变量 chip、切换 `第一条消息等初始化完成` 开关并恢复 | 标签为 `通用`、`文件夹 1`（带数量）、`技能`、`MCP 服务器`、`工作树`；通用有 `名称` 输入、`更改项目图标`、`更换…`、`移除…`；文件夹页显示扫描结果（`lab 里没有别的仓库`），`添加文件夹` 菜单含 `选择文件夹…`、`输入路径…`（多根项目目录模型），并有 `重新扫描`；技能与 MCP tab 在无项目级项时提供 `去添加` 跳转入口；工作树有真实可保存配置：`分支名`（默认 `kettu/{slug}`）+ 变量按钮 `{slug} 消息要点 / {type} 改动类型 / {issue} issue 号`（OCR 验证点击后插入为 `kettu/{slug}{type}`）、`要复制的文件`、`初始化命令`、`第一条消息等初始化完成` 开关（翻转并恢复成功） | 原始证据 `project-settings-工作树.png`（`target/night/`） |
| 导入会话（项目菜单 `导入会话…`） | 打开导入对话框，查看筛选、来源与右侧详情后取消 | 标题 `导入会话`，说明 `直接读取本机 CLI 历史目录，不启动 Agent，也不会修改原始会话文件。`；搜索框 + `全部目录 / 仅当前项目` + 来源 Agent 计数（`全部 1 / Pi 1`）；左侧会话列表（分支与轮数），右侧详情含 `归属项目`、`执行目录`、`安全边界 只读扫描`、`来源配置`、`导入方式 原生续接`、`首条提问（按需读取 · 不落盘）`、`最近回复摘要` 和 **`作为副本续聊 >`** 切换入口；底部提示支持点击多选或悬停一键导入 | `import-sessions-dialog.png` |
| 归档与恢复（侧栏归档 → `显示已归档` 子页 → 悬停恢复） | 点击会话行 `归档`；`lab 的更多操作` → `显示已归档`；在已归档列表悬停两条会话分别点 `恢复`；关闭设置验证回侧栏 | 归档后 `Demo conversation` 立即从侧栏消失；`显示已归档` 打开 `设置 → 存储` 下的 `已归档会话` 子页（搜索、`项目`/`智能体` 筛选、`按时间/按项目` 排序与 `清除筛选`）；列表按日期分组，行按钮为 `打开“…”`，悬停浮出 `恢复` 与 `删除…`；两条会话点 `恢复` 后都重新出现在侧栏（已断言 `sidebar after restore` 包含两者） | 原始截图与文本断言在 `target/night/kettu-pages/restore/` |
| Bot 全生命周期与 14 个设置子页 | `新建 Bot` → 填 `名字` 与 `职责`（重进表单时发现上次未提交的 `名字` 草稿被保留）→ 滚到底部点 `创建` → 主页切 `任务`/`记忆` 标签 → 点右上 `设置` 齿轮 → 左侧 14 项逐项点击 → `暂停与删除` → 取消勾选 `先导出…zip` → 点纯 `删除` → 验证侧栏计数与头像消失 | 新建页顶部模式分段 `在 Kettu 里建 / 连接外部账号`；名字输入实时生成 `@代号`（重名提示“不可与其他 Bot 重复”）与实时工作区名（`CUA Bot 的工作区`）；有 `住在 本机 · 单实例` 与模型选择器；`职责 ROLE.md` 带 `从示例开始` 与“第一句作为简介初稿”说明；`资源` 区含自动工作区、`+ 添加项目、文件夹或整台电脑` 与 SSH 项；底部 `取消` / `创建`；Bot 主页含主对话 Composer（起始建议如 `汇总近期各项目的进展与待办`）与右侧 `任务 / 记忆 / 文件` 标签；14 个设置子页全部实测进入并有独立标题：身份（换头像/暂停/编辑）、智能体（模型与级别）、技能和 MCP（添加/也用电脑里已装的）、项目和电脑（已授权）、SSH 服务器（审计日志）、工作区（查看文件/在文件管理器中显示/默认在项目列表展示工作会话）、渠道（去看插件）、Webhook、定时任务（为 Bot 新建定时任务）、别的 Bot（设为私密 Bot / 别的 Bot 能否交活过来）、通知（等你时/做完时/没做成时）、限额（同时在做/一天最多/触发来的会话时限）、主电脑（换一台…/跨设备同步模式）、暂停与删除（暂停/导出 zip/删除）。删除弹窗默认勾选 `先导出对话、记忆和工作区（.zip）`、按钮 `导出并删除`；取消勾选后按钮变为纯 `删除`，确认后侧栏 `Bot 1` 恢复为无计数且头像消失 | `bot-home-created.png`、`bot-delete-export-dialog.png`（纯删除后验证图在 `target/night/`） |
| 侧栏、底栏与顶栏全局控件 | 读取侧栏 `Bot` 折叠头与菜单、项目行悬停按钮（`更多操作`、`在 lab 中新建会话`）与右键/更多菜单全项；点底栏 `本地`、`远程访问`、`设置`；点顶栏 `活动` 切换侧栏模式 | 项目更多菜单实测项：`新建会话 Ctrl+N`、`新建定时任务…`、`置顶`、`移入分组`、`打开方式`、`导入会话…`、`归档已完成会话 1`、`显示已归档`、`项目设置…`、`更换文件夹…`、`归档项目`、`移除项目…`；底栏 `本地` 菜单含 `本地/远程访问/设置/用量/更新内容 0.2.1/键盘快捷键 Ctrl+/ / 文档与帮助 / 在 GitHub 上 Star Kettu`；底栏 `远程访问` 实际打开 `设置` 的 `远程控制` 页（拓扑、`远程访问已关闭` 状态与说明）；顶栏 `活动` 按钮把左侧栏从 `项目和会话` 切换为 `活动` 时间线（显示 `等你处理` 分组和待确认步骤卡，再点切回）；窗口右上角 `关闭` 在默认“退出 Kettu”下会正常退出应用并触发桌面会话清理 | 原始证据 `activity-feed-open.png`（`target/night/`） |

### 未在隔离环境冒充完成真机验收的边界

- 移动设备面板显示真实空态 `没有找到设备`（`装上 Xcode 才有 iOS 模拟器，装上 Android SDK 才有 Android 模拟器；真机用数据线连到这台电脑`）。本机未连接实体手机或启动模拟器做触控投屏验收。
- 市场公共目录、GitHub 仓库拉取与 Kettu 账号 OAuth 位于隔离断网命名空间内，只验证了真实离线/错误提示、重试入口和已装内容可用性；未声称真实远端下载或 OAuth 登录成功。
- Kettu 云同步、订阅/套餐扣费、真实外部渠道（飞书/Slack 等）连接与 macOS 灵动岛/Dock 角标属于外部服务或平台专属能力，本轮仅核对源码与离线/平台分支界面，不计为已真机验证。

## 4. 对照 Aster 本轮已落地的实现

以下改动均已在 `/root/code/NEO-ASTER-AI/Aster` 工作区实现并通过测试（全工作区 `cargo test --workspace --locked` 在最终代码上当前 S130 最终代码为 35 个测试目标 **1126 项通过、0 失败、4 项忽略**（S129 阶段曾为 31 目标 956 项）；`cargo clippy --workspace --all-targets --locked -- -D warnings` 严格通过）：

| 能力/交互 | Kettu 实测参照 | Aster 实现与验证 |
|---|---|---|
| 布局/外观设置归位与真实侧栏控制 | Kettu 布局页管理侧栏样式、跟随、活动时间与页面显隐，外观页只管颜色/缩放 | `侧栏宽度/恢复默认侧栏` 移入布局；`经典/活动栏`（活动栏为真实图标按钮列）；`自动跟随当前会话`、`在会话行显示最近活动时间`、侧边栏 5 页面显隐（隐藏后命令面板动作仍可打开）与 `恢复布局默认`；全部写入本机 `prefs.toml` 并兼容旧配置（如 `auto_review` 读取别名兼容，序列化为 `auto_open_approvals`）；侧栏/设置单测与真窗口落盘断言覆盖 |
| 对话 `会话宽度` 归位 | Kettu 在对话显示组提供 `标准/宽版` | `会话宽度` 以 `标准/宽版` 分段放在对话页（复用 `wide_chat`，上限 672 / 1040），发送键文案按平台区分；`自动展开审批` 从通知移到对话 `审批交互` |
| 通知与提醒诚实且可用 | Kettu 通知页有预览测试与 6/15/30 秒/手动停留时间；`turnEnded` 默认开 | 参考 Kettu 接入 `cpui-notify` 系统通知：窗口前台显示应用内 toast（顶部居中不遮挡输入区）、后台发送系统横幅（按会话键替换、已读/处理后撤回、点击聚焦并打开对应会话），通知页展示系统通知权限/服务状态、支持请求权限、`发送系统测试通知` 与 `播放提示音`（默认静音），保留 `发送测试提醒` 与 `应用内提示停留时间`（`0/6/15/30` 秒校验持久化，`0` 对应 `.persistent()`，普通通知同样应用时长）；toast 统一放在顶栏下方居中（`ToastPosition::TopCenter` + 52px inset），不再遮挡右下角 Composer 模型/发送按钮与底栏控件 |
| 本机浏览器清除数据 | Kettu 浏览器页有 `清除浏览数据` 确认框 | 浏览器页标明本机临时 Chromium 与 Aster 预览偏好，新增 `清除浏览数据` 确认框，调用真实 `Browser::clear_data` 释放 worker/临时 profile，在 `Page::Browser` 时按关闭逻辑返回会话；测试覆盖取消与确认均不伪造后端写入 |
| 从这里重新编辑（多轮回退回填） | 实测 Kettu 点击后**立即**回退该轮及之后轮次、prompt 进输入框并聚焦、`已回退 1 轮` + `放回原处` 一键撤销，无确认模态 | 新增 `Call::RewindTurns`：存储单事务按 `seq DESC` 回退目标轮及后续活动轮，维护正确 `rewind_order` 放回栈并清理 `native_sessions`，Viewer/运行中/待审批/非目标会话拒绝且原子回滚；用户消息行与 `会话操作` 菜单的 `从这里重新编辑` **直接执行不弹模态**（可在 busy 时 disabled），通过 `sync_rewind` 将目标 prompt 拼到现有草稿上方并调用 `request_composer_focus` 自动聚焦输入框，`放回原处` 通过 `Call::RedoTurns` 一键整批恢复并还原未手动改动的回退前草稿（原单轮 `Redo` 保留给文件检查点联合恢复）；消息行与菜单合并为单一 `从这里重新编辑` 入口并与同行 `从此轮分支` 统一为 icon-only（保留 tooltip 与无障碍名）；存储原子性/顺序测试、桌面即时分发/禁用态测试及真窗口 CUA（历史 1→0→1 顺序恢复）通过 |
| 对话与文件联合恢复 | Kettu/Nimbeam 按提示回退可选对话与文件 | `RestoreTurnWithConversation` 走独立协议变体与 `turn_checkpoint` 审批，边界与文件安装同事务提交（中途写盘失败回滚 redo 栈与对话）；边界失配时复选框仍可取消勾选以继续纯文件恢复，不卡死（新增回归断言） |
| 工作流并行与循环编排 | Kettu 蓝图支持并行分叉与回边、节点重跑；Nimbeam 有轮数循环 | `Step::Parallel`（每分支独立空目录或指定空闲 Git worktree、防同目录并发、全部完成后按序合并）、`Step::Repeat`（限轮与 `until` 提前退出、必经目标校验防绕过审批、步数/任务预算上限）、失败 `Retry`（CAS 校验 `failed_step`、沿用已完成分支结果并提示外部副作用检查）、循环回访 `Question` 的 `AnswerStep`（防旧轮回答误推进）、执行轨迹与分支会话跳转。本轮新增 6 项 `validate` 测试 + 10 项 Server 真实运行端到端测试（门控不提前 join、失败重试只重跑失败分支、取消传递子任务、隔离目录 0700、轮数/until、多轮 AnswerStep 防陈旧），另有 14 项既有 workflow runtime 测试全部通过 |
| 跨域与跨主机搜索、命令面板 | Kettu `Ctrl+K` 有全域 scope 与消息搜索、范围切换 | Aster 命令面板扩至 10 个 scope（全部/会话/机器人/运行任务/消息/工作流/产物/定时任务/项目/设置），消息域支持至少 2 字、12 词/512 字节校验、160ms 防抖、4 并发最多目标与 12s 超时、显式勾选后才跨已连接主机并发搜索（断线主机按主机汇总失败并可重试）、精确跳转到会话消息并短暂高亮；存储搜索先查提问/回复/steering 后查标题、修复多词跨字段误命中和 Unicode 小写偏移。修掉原测试依赖空查询前 6 条顺序的脆弱断言（现在验证截断 `查看全部` 入口与 scope/关键词精确命中） |
| 收件箱全键盘批处理与分屏归属 | Kettu 支持键盘处理待办 | 支持上下/Home/End 移动、M 已读、S 稍后、R 回答、单题 1–9 选择、`Ctrl+Enter` 提交、窄屏 Enter/Esc 进出详情，带防陈旧选中与连发守卫、帮助浮层。审查后补修分屏作用域：主/副窗格键盘 owner 跟随当前键盘焦点而非粘滞，裸键在键盘焦点不在本窗格时直接忽略（避免焦点在另一窗格按钮上时按 `M`/`1` 改写收件箱） |
| 上下文窗口真实用量接通 | 实测 Kettu 底栏 `上下文已使用 X%` 与弹层 `已用 … / 12.8万 tokens`、`剩余` | 新增独立 `ContextUpdated` 事件与 `ContextUsage`（不改 `Usage` 计费 SQL、不迁移表、旧端互操作安全）：ACP 解析 `usage_update` 的 `size/used`、Codex app-server 解析 `modelContextWindow` 与 `last.totalTokens`（不用累计 `total`）、Codex CLI 解析 `token_count.info`、Pi RPC 读模型 `contextWindow` 与最后一条非错误 assistant `totalTokens`（compaction 后清空为未知直到下次回复）。桌面 `TurnUsage` 按可见历史任务接收最新事件并替换 `window: None`；驱动未提供字段或首轮前仍诚实显示未知，不把未知当 0 |
| 定时任务运行记录、复制与项目入口 | Kettu 详情常驻 `运行记录` 列表与 `立即运行`；任务可复制 | 读取既有 `routine_runs` 表关联 `tasks` 返回最近 50 次运行（截断输出预览到 300 字符，含状态/来源/时间/错误），仅 `can_review()` 可见；卡片下方折叠区显示加载/空态/运行条目与 `打开会话`、`再次运行`，并在任务状态变化时自动刷新；`复制` 客户端预填唯一“副本”表单（点击不发 Create RPC，保存才创建）；项目右键末尾新增 Admin 专属 `在此项目新建定时任务…`（只选本项目未归档会话，项目无会话时给出明确错误而不借用其他项目会话） |
| 右侧看板（Board）Shelf 与启动卡 | 右侧看板汇总面板与卡片启动台 | 新增 `Tab::Board` 与第 9 张启动台卡（追加在末尾，保持前 8 卡索引、背景色与像素测试坐标不变，浅/深全新 pastel 配色与三列插画）：包含 `当前会话`、`进行中`、`工作区与 Git`、`产物`、`最近动态` 可折叠分区，按钮分别对应回对话、按权限与快照确认的停止任务、跳 Git/文件/终端/产物面板、定位最近结束轮次等真实行为，不伪造 diff 数或统计 |
| MCP 服务从 UI 添加/删除与即时发现 | `+ 添加` 的 MCP 表单（`地址或命令`、`名字`、可选 Bearer 密钥） | `ExtensionAction::{AddServer, RemoveServer}`（Admin-only RPC，权限由 Server 强制）、SQLite `mcp_servers` 表（迁移 v23）持久化 + `McpRegistry` 运行时热加载（静态 `[mcp.*]` 名不可覆盖/删除，坏持久行跳过并告警不阻塞启动）；HTTP 密钥仅存 0600 私有 token 文件（DB/回复/审计/日志不含明文，`SecretString` Debug 打码），stdio 解析引号 argv 不经 shell 并在独立 0700 私有 HOME/npm-cache 运行；添加成功后 UI 自动发送 `Op::Tools` 完成真实连接与工具发现；删除有确认并清理缓存/凭据。边界：仅支持现有 HTTP（HTTPS 或字面回环 HTTP）Bearer 与无密钥 stdio，不支持自定义 HTTP Header/OAuth/env 注入 |
| 工作流保存后运行选择竞态修复 | 保存当前编辑的工作流后立即运行应运行该工作流 | 修复 `Reply::Workflow` 未立即 upsert 到 `self.list` 的本地帧竞态（列表在异步 `List` 回包前重绘会把下拉索引回退到 0 并覆盖刚设置的 `self.selected`）；现在保存回包立即 upsert 进列表并设选中，多帧绘制回归测试验证不会跳回旧流程 |
| 命令面板 Harness 深链与面板布局修正 | `Ctrl+K` 搜 Harness 应直接进 Harness 目录；搜索/命令结果分组不应被挤压错位 | 新增 `PaletteAction::OpenFleet(FleetView)`：`打开 Harness` 动作与设置搜索项 `Harness 目录` 都调用 `open_fleet_view(FleetView::Harness)`，修正原先 `打开 Harness` 只开 `Page::Agents` 并重置到“智能体”实例 tab、以及 `Harness 目录` 设置项只开设置父页 `智能体与模型` 的深链偏差（新增单测 `harness_query_enters_the_real_harness_catalog`）。另修复跨域搜索面板 `ui.list` 行内组标题与结果行同级导致结果行被挤到右半宽的问题（外层统一 `ui.column().w_fill()` 包裹，真窗口 OCR 验证全宽渲染与 Enter 打开结果） |

### 真窗口 CUA 与全量回归验证（Xvfb 隔离屏幕 + 真实 Server/Desktop 进程）

**Aster 自身真窗口 CUA（AT-SPI 点击/XTest 输入 + 中文 OCR + 后端 RPC/SQLite/落盘断言，全部通过）** —— 代表性截图已归档到 `docs/screens/`：

- 布局开关与 `恢复布局默认`、`紧凑图标栏` 写 `prefs.toml`、隐藏侧栏 `总览` 后从命令面板 `overview` 打开再恢复；宽版/标准会话宽度；`发送测试提醒` toast OCR 可见并可点 `查看收件箱`；停留时间下拉切 `15 秒` 持久化再恢复 `6 秒`；浏览器清除数据取消/确认路径。截图：`layout-top.png`（在 `target/night/aster-cua/`）、`test-toast-visible.png`。
- `从这里重新编辑` 无模态直接回退（后端 history 1→0）、prompt 回填中文输入框并聚焦、`放回原处` 恢复（0→1）。
- 消息域跨会话搜索：`needle-quartz-4271` 在 `消息` scope 下结果全宽渲染，`Enter` 直接打开目标结果并关闭面板。截图：`docs/screens/parity-palette-message-fixed.png`。
- 上下文真实用量：向 ACP fixture 发 `usage_update {size:128000, used:25600}`，底栏按钮显示 `上下文已使用 20%`，点击弹层显示 `窗口上限 12.8万 / 已用 2.6万 / 剩余 10.2万` 且无“未提供窗口上限”降级提示。截图：`docs/screens/parity-context-real-window.png`（弹层展开原图在 `target/night/aster-cua/context-popover-open-real.png`）。
- 工作流：并行模板从 UI 创建并跑出 `已完成` 与分支轨迹；Repeat 模板 `CUA Repeat Flow` 保存后**立即运行命中的正是刚保存的新流程**（非列表索引 0 的旧流程），运行 `已完成` 且轨迹含预期 `repeated` 跳转次数。截图：`docs/screens/parity-repeat-workflow-completed.png`。
- 右侧看板：启动台第 9 卡打开 Board Shelf，各分区折叠/展开与 `回到对话` 返回会话实测通过。
- MCP UI 闭环：市场 → MCP 页 `添加 MCP 服务器` 填名字 `ui-mcp-echo` 与绝对路径命令 `/usr/bin/python3 <repo>/tests/mcp.py` → `添加服务` → 自动 `Op::Tools` 发现并渲染 `echo` 工具 → `移除` → `确认移除` 后列表清空。截图：`docs/screens/parity-mcp-auto-discover.png`。

**自动化套件最终结果（均在不含 mise shims 的干净 PATH 下跑最终二进制）**：

- `cargo test --workspace --locked`：**31 个测试目标，956 passed / 0 failed / 4 ignored**（`target/night/final-ws-test.log`）；`cargo clippy --workspace --all-targets --locked -- -D warnings` 通过（`target/night/final-clippy.log`）；`git diff --check` 通过。
- `python3 scripts/qa-desktop.py --bin-dir /var/tmp/aster-bin-final --jobs 1`（二进制复制到 nobody 可执行的 `/var/tmp`，避免 `/root` 0700 权限挡住 `browser-nonroot`）：**29/29 passed，0 failed**（日志 `target/night/qa29-serial-final.log`，含 `git-push`、`studio`、`studio-ssh`、`browser-nonroot`、`harness` 全过）。
- 独立真窗口 parity 脚本全部通过：`workbench_parity.py` **13/13**（`WORKBENCH_PARITY_OK (13 checks)`）、`harness_parity.py` **5 项**（本地 fixture 真实安装 `@earendil-works/pi-coding-agent@7.8.9`、后端重扫与私有 release 落盘校验、慢速 8.0.0 更新取消后 staging 清理与回滚保持 7.8.9）、`keyboard_parity.py` **4 项**、`project_parity.py` **7 项**、`usage_parity.py`（`USAGE_PARITY_OK`）、`package_config.py`（3 tests OK）。
- 为配合合理的 UI 演进对测试定位器做了最小同步（**业务断言均未删除或放宽**）：`tests/desktop.py` 中 `文件变更历史` 菜单项改为按文字带定位（菜单新增 `从这里重新编辑` 项）；`tests/workbench_parity.py` 在比较静态线程 ROI 前等待 6.5 秒让上一轮 `completed` toast 自然消退（两图线程正文差异像素在 toast 外为 0）；`tests/harness_parity.py` 适配上游 `589da4d` 改版后的目录文案（旧脚本引用的 `底层程序目录` 在干净 HEAD 已不存在），并通过 Pi 卡唯一 `RPC` 标题定位卡片（避免搜索 `pi` 同时命中提供方 `Anthropic` 导致误点 Claude 卡）。

### S130 五大缺口补齐实现与验证（本轮按用户指定清单全部落地）

用户指定要求补齐的第 5 节中的 5 大类缺口，本轮已全部实现为真实闭环，并通过了单元/集成测试、全量回归、独立审查修复与同一隔离实例下的 **9/9 真窗口 CUA 全绿验证**。

| 大类 | 本轮真实实现内容 | 验证证据 |
|---|---|---|
| 定时任务进阶 | `ScheduleSpec` 支持 `Once/Interval/Daily/Weekly/Cron` 五模式（本地时区与 DST 由纯 Rust 公历 + SQLite `localtime` 精确处理）；表单分段 `每隔/一次/每天/每周/Cron`、非法时间红字与禁用保存、`预览` 实时拉取并显示 `未来三次` 本地时间列表；`由 Bot 来做` 绑定（`routines.bot` 关联，触发经 `trigger_for_routine` 走 Bot 工作区/限额/提示词注入）；运行记录展示 `duration_secs`（按任务最后事件时间减触发时间计算）；`tick` 按五模式计算下一次（Once 触发后自动停用、忙碌时延后 15 秒重试不丢单），每次触发用独立 SQLite SAVEPOINT 隔离且后台循环永不因单任务错误退出 Server | `schedule.rs` 10 测 + `routine_schedule.rs` 11 测（含忙碌延后、失败隔离、Enable 按预设恢复）；真窗口 `01-five-mode-cron-schedule`：填 Cron `*/20 * * * *` 预览未来三次 `01:20/01:40/02:00` 并保存断言 RPC `schedule.kind=cron` |
| MCP 高阶与公共市场 | `AddServerAdvanced` 支持自定义 HTTP Header 与 stdio 自定义 env：值写入 Server 0600 私有 JSON 文件（DB `mcp_servers.spec` 只存文件路径，密钥不入库/审计/Debug），stdio 在 `env_clear` 与白名单后注入 env 且拒绝覆盖私有 `HOME`/`npm_config_cache`。MCP OAuth（RFC 9728/8414/7591 + PKCE S256 + `127.0.0.1` 回环回调与手动粘贴双模式 + `refresh_if_due` 全局锁双检自动刷新与原子回写）对本地真实 HTTP mock 走完 discovery/register/PKCE 校验/换票/自动 refresh 与 MCP 调用。公共远端目录默认关闭、用户配置 URL 后开启同步（限超时/限跳转/限 4MB，按 `Skill` 序列化重算 sha256 比对声明 digest 防篡改），同步/安装后自动重拉 `Catalog` 刷新列表，断网保留已缓存与已安装技能并显示黄色 `连不上市场 / 装好的东西照常能用` + `重试` | `mcp_advanced.rs` 4 个端到端集成测试 + `aster-mcp` 16 测（含 4 并发刷新只发 1 次 refresh 请求）+ 桌面 22 测；真窗口 `03-mcp-env-private-storage`（DB 无密钥、0600 文件、删除清理文件）与 `04-public-remote-market-and-offline`（同步、点安装远端包成功、OCR 验证黄条） |
| CLI 导入与请求审计 | 只读扫描 Claude/Codex/Pi JSONL（跳过 symlink、限单文件 32MB/5000 文件，`spawn_blocking` 不阻塞 async worker；搜索/来源/全部目录或仅当前项目过滤分页），服务端导入时重新 canonical 路径复核并在单事务内落 completed 轮与事件（源文件字节/mtime 不变）；原生续接在满足协议与 cwd/header 严格条件时写 `native_sessions`（adapter=`spec.key()`，last_task 为已 completed 导入任务），不满足时自动降级副本并写明原因。请求审计新增 `model_requests` 表：OpenAI Chat 在宿主直发 HTTP 的所有成功/失败/流断退出路径写 `granularity='http'` 明细（真实耗时 ms、HTTP 状态、input/cached/output/reasoning tokens、system prompt/messages/tools 分段），其它子进程协议经 `record_usage` 钩子写 `granularity='turn'` 轮级行并在 UI 明确标注边界；右侧新增 `Tab::Requests`（`请求`）与第 10 张启动卡（启动卡末尾追加、原 9 卡位置颜色不变） | `cli_import.rs` 集成测试（三源导入、原生绑定与降级、部分失败隔离、源文件不变）+ `chat.rs` 审计测试 + 桌面 5 测；真窗口 `05-cli-history-import-ui`（对话框扫描导入会话，history 为 completed 且源文件字节不变）与 `06-llm-http-request-audit`（UI 输入发送 OpenAI Chat SSE 回复后打开请求面板展开，后端验证 http 行耗时/token 非空） |
| 需求工作台、查找/计数、工作流增强 | Kettu 式 `需求` 页（`Page::Features`）：任务说明卡、左侧步骤列表、右侧 `步骤详情/待处理/交付物/节点绑定` 四页签（待处理带数量与真实空态文案，批准按钮受 `can_review` 角色守卫），底部 `带输入重跑` 调 `FlowAction::Rerun`（按原 run 不可变 spec 新建 run、原 run 不动）并自动切到新运行；工作流版本审批门禁（`approval_required`/`approved_*` 列、`ApproveVersion` 乐观 revision 校验与 audit、`start` 与 `rerun` 统一拦截未批准版本）且 Rerun 用 BFS 屏障禁止跳过未批准的 `Step::Approval`；零依赖 YAML 解析/序列化（语义无损 round-trip、≤512KiB/≤64 层嵌套限制防栈溢出）与桌面画布↔YAML 编辑/导入自动识别；新增 `BoundAgent` 节点支持 `model`/`reasoning_effort` 写入 `task_turn_options` 被 runtime 真实执行读取（并新增全协议统一 `model_allowlist` 校验）及 `host` 主机亲和约束；`Ctrl+F` 改为出现级 `i / N` 计数与 `rich_text` `.bg()` 用户气泡和 Markdown 内联高亮（当前命中深色区分）；命令面板 10 个 scope 在非空查询时显示各域精确计数（消息域后台直连 RPC 取精确计数不进 UI 动作队列） | `yaml.rs` 26 测（含 7+ 种 Step round-trip 与深度/大小拒绝）+ `workflows.rs` 审批/Rerun/BoundAgent/FeatureDetail 测试 + `find.rs` 测试；真窗口 `08-feature-workbench-and-rerun`（真实待处理审批通过 UI 批准推进 + Rerun 新建 run）与 `09-gate-ctrlf-and-scope-counts`（门禁未批准拦截/批准放行、OCR 读到计数 `1/3` 与高亮、`全部 1` 等计数按钮） |
| 侧栏多选与项目模型 | 侧栏 `selected_many`/`multi_mode` 纯内存多选（右键单一 `加入多选`/`退出多选` 入口进入即选中该行；多选态点击会话行任意位置即切换选中并高亮、勾选蓝圆，取消最后一项自动退出多选），底部浮层批量 `归档`/`停止`/`取消选择`（去掉了在侧栏必失败的回收站 `恢复` 假按钮；操作后清空选中并退出多选）；会话右键菜单带标题与主机头信息，末尾含归档与红色 `删除...`（仅 `Admin` 角色可见；确认后执行不可逆 `Call::Purge` 永久删除会话子树及全部数据库关联记录，不进入回收站、不删磁盘项目文件；非空闲或终端未关闭时确认禁用并提示原因）。归档页保留原有「移入回收站」（`Call::Delete` 软删除）与还原能力不变。项目多根 `extra_roots` 与 `project_configs` JSON 持久化（乐观锁 `expected_updated`、规范路径校验），只读 `List/Read/Download/Find` 可访问额外根（存储 canonical 根路径不二次解析根防 symlink 替换逃逸 + `O_NOFOLLOW` 打开文件），写入/Git 写/终端仍严格限主根。项目级 MCP `mcp_restricted` 在 `/agent-mcp` 网关强制过滤工具列表与调用（DB/JSON 异常时 fail-closed 拒绝外部调用）；项目技能 `skills_restricted`/`skill_names` 在 `UseSkill` 执行入口强制白名单拦截（未勾选技能报错不建任务）。工作树模板支持 `{slug}/{type}/{issue}` 变量 chip 插入、复制文件（防 symlink/越界）、`init_command` 执行（`wait_init` 同步等待非零退出报错或后台事件通知），未配置项目保持原分支默认行为 | `project_config.rs` / `aster-execution` 测试 + `project_config` Server 集成测试 3 项 + 项目技能白名单单测；真窗口 `07-sidebar-multi-and-project-config`（侧栏多选批量归档 RPC 验证、项目多根与模板保存后 RPC `get_project_config` 验证） |
| 服务端 Bot 域（第五大类内指定项） | 新增 `bots`/`bot_sessions`/`bot_memories`/`bot_runs`/`bot_webhooks` 五张表与 `Call::Bot`（22 个 action）；自动工作区 0700 目录与 `ROLE.md` 同步落盘、唯一 `@alias`；任务执行把 `ROLE.md`+记忆+选中技能 instructions 注入 prompt 并写 `task_turn_options` 模型；记忆版本覆盖/撤销；限额（`max_concurrent`/`max_daily`/paused）入队事务强制拒绝 + 后台懒启动巡检按 `session_time_limit_secs` 真实取消超时任务；`notify_waiting/done/failed` 开关真实控制收件箱通知事件；`/v1/bot-hook` Bearer SHA-256 哈希校验与 60 秒限流及 `request_id` 幂等；SSH `BatchMode` 真实探测与审计日志；主电脑 `primary_host` 亲和限制与 `local_only`；导出 zip（含 `bot.json`/`ROLE.md`/`memories.json`/`sessions.json`/`workspace/`）返回 base64+sha256，桌面校验 sha256 并原子写盘**成功后才发 Delete**（写盘失败绝不删）。桌面 Bot 页默认保留原 `角色档案`（原像素坐标不动），顶部同高度行内切 `Bot 工作台` 提供 Bot 主页（任务/记忆/文件）与全部 14 个设置子页 | `bots.rs` 12 测 + `bot_domain.rs` Server 集成测试（含 HTTP `/v1/bot-hook` 触发）+ `aster-artifact` zip 测试 + 桌面 Bot 14 子页渲染测试；真窗口 `02-bot-domain-14-pages-export-delete`：14 子页逐个点击进入无崩溃、导出 zip 到本地真实路径并用 `zipfile` 校验成员与 ROLE.md 内容、Bot 列表删除归零 |

**S130 全量验证数字与审查闭环**：
- 全工作区 `cargo test --workspace --locked`：**35 个测试目标，1126 passed / 0 failed / 4 ignored**（`target/night/gap5-ship-ws-test.log`）；`cargo clippy --workspace --all-targets --locked -- -D warnings`：**通过（0 警告）**（`target/night/gap5-ship-clippy.log`）；`git diff --check` 通过。备注：既有 `discovery` 测试的 `VERSION_TIMEOUT=500ms` 在多套件并发 spawn 子进程时偶发读空版本字符串，单独运行与立即重跑全量均 100% 通过。
- `scripts/qa-desktop.py --bin-dir /var/tmp/aster-bin-final --jobs 1`：**29/29 passed**（`target/night/gap5-ship-qa29.log`）；`workbench_parity.py`（13/13）、`project_parity.py`（7/7）、`keyboard_parity.py`（4/4）、`usage_parity.py`、`harness_parity.py`（5/5）、`package_config.py`（3 tests）全部通过。
- 独立 reviewer 只读审查（未运行 cargo）**未发现 P0**，确认密钥不入 DB/审计/日志、extra_roots 不扩大写入/Git/终端权限、审批门禁 hash 一致、`BoundAgent` 真实生效等关键点；审查提出的 **8 个 P1 全部修复并补回归测试**（五模式 Enable 误提前触发、定时任务单点报错退出 Server、非 Linux 本地时间回退 UTC、CLI 同步扫描阻塞 worker、Rerun 绕过版本门禁与 Approval 节点、YAML 无深度上限栈溢出风险、OAuth 端点明文 http 与链路本地元数据 SSRF、侧栏无效恢复按钮），另修复了审查指出的 P2 项（并发 refresh 双花、Cron u32 步长溢出、extra_root 根目录 symlink 替换逃逸、MCP 网关 fail-open、Feature 页旁路误接管、`SaveRoutine`/`save_workflow` 审计缺失、项目技能白名单缺运行时消费点等）。
- **同一隔离实例一次性 9/9 真窗口 CUA 全绿**：报告 `target/night/gap5-cua/gap5_cua_final_report.json`；归档截图与清单在 `docs/screens/gap5-cua/`（9 张场景完成图 `01`–`09` + 5 张关键过程图，含未来三次预览、`1/3` 内联高亮、离线黄条、请求审计展开等实拍）。

## 5. 仍未实现的对照缺口与已实现项的真实边界（诚实清单）

S130 后，此前第 5 节列出的**五大类可工程落地缺口**（定时五模式/Bot 绑定、MCP OAuth/Header/env/远端目录、CLI 导入、单次请求审计、需求工作台、查找内联高亮与 scope 计数、工作流版本门禁/YAML/节点绑定、侧栏多选/项目多根与项目级配置、服务端 Bot 域）均已实现并验证。以下仅保留**仍未实现或属于外部服务/平台架构边界**的项目，以及上述已实现能力的明确使用边界：

### 仍未实现的功能域（不以假开关冒充）

| 缺口 | Kettu 实测依据 | Aster 当前状态与原因 |
|---|---|---|
| 账号、云同步与系统级平台集成 | Kettu 账号/订阅/云存储/端到端加密云同步；系统通知/声音/角标/灵动岛、开机自启、全局热键与截图、外部浏览器扩展/Chrome 直连/登录态导入 | Aster 为主机直连 + 设备邀请/授权架构，无 Kettu 云账号与订阅服务；系统通知（`cpui-notify`）与系统提示音开关、单实例转发与聚焦、系统托盘图标与菜单、全局唤起快捷键（默认关）及关窗隐藏/最小化策略（`cpui-desktop`）已接入；自定义场景音效/灵动岛、自启、外部浏览器扩展桥未接入 |
| 云端公共市场托管与扩展原生市场视图 | 官方公共技能/MCP/工作流/主题/卡片市场、OAuth 安装授权、主题包市场与卡片原生渲染 | 已实现**自配远端 URL** 的公共技能目录拉取/校验/安装与离线降级；Aster 不托管官方公共仓库、不接市场 OAuth 账号体系，主题包/卡片原生扩展渲染未实现 |
| 通用 Computer Use（Agent 接管桌面） | Kettu Computer use 权限、允许/屏蔽应用、桌面 Agent 自动化 | Aster 有远程桌面查看/授权控制、移动投屏触控和内置浏览器人工导航，未实现 Agent 通用桌面接管与权限四态控制（`FEATURE_MATRIX` O29） |
| 跨平台与真机验收 | Kettu 在 macOS/Windows/iOS/Android 的完整体验 | 本轮桌面实操、安装与 CUA 均在 Linux/X11（含隔离 fixture）；Windows/macOS 原生窗口、跨 DPI、Android/iOS/HarmonyOS 真机需独立环境验收 |

### S130 已补齐能力的真实边界（使用与验收时须知）

- **定时任务**：调度时间按 **Server 本机时区** 计算（前端输入本地时间经 `mktime` 转换，Linux 与 macOS 走 POSIX `mktime/localtime_r`，Windows 代码路径已写但未真机验证）；`由 Bot 来做` 绑定 Bot 时任务进入该 Bot 会话与限额/超时体系。
- **MCP OAuth 与凭据**：遵循安全最小暴露，OAuth 端点与元数据地址强制 `https` 或本机回环（显式拒绝 `169.254.0.0/16`、`fe80::/10` 链路本地/云元数据地址与非回环明文 http），因此**仅支持 http 的非本机内网 IdP 会被拒绝**（应配 https）；Header/env 密钥存于 Server 0600 私有文件而非桌面系统钥匙串，跨机远程 Server 时密钥保存在 Server 所在主机；不支持 OAuth Device Code 无浏览器流与企业私有 IdP 特殊字段。
- **公共市场**：目录格式为 JSON 技能清单（`{"packages":[{name,version,description,instructions,digest?}]}` 或数组），由用户自填 `http(s)` URL（开启默认关闭），不提供 GitHub 仓库一键抓取导入与市场详情页富媒体预览。
- **CLI 导入与原生续接**：只读扫描当前 Server 主机的 `$HOME`（或 `ASTER_CLI_HISTORY_HOME`）下的 `.claude/.codex/.pi` 目录；原生续接需目标 Agent 的协议、`resume` 与目录条件匹配（Pi 要求 cwd 严格相同、Codex/Claude 要求对应 CLI 协议与合法 session UUID），ACP 一律降级副本；本机无 Claude Code 历史样本，`Claude --resume` 代码路径与 JSONL 解析已单测但未做真实 Claude CLI 续接真机验证。远程 SSH 主机扫描的是远端 Server 文件系统。
- **LLM 请求审计**：只有 `openai-chat` 宿主直发 HTTP 能看到单次 API 请求的耗时、HTTP 状态、消息/System prompt 与 token 明细（当前请求体不发送 `tools` 定义故显示未携带）；ACP/Codex/Pi/CLI 子进程内部可能进行多次模型调用，Aster 只能拿到轮级汇总用量并标为 `轮级汇总`，单次内部请求不可见处一律显示 `—` 或边界说明，不伪造 0。审计表当前每会话保留最新 200 条查询窗口，暂无分页加载更早历史。
- **工作流**：版本审批门禁默认关闭（保持既有工作流可直接运行），用户在编辑器开启后新版本须 `can_review` 角色批准；YAML 为语义级无损（字段、类型、`{{input}}` 等字符串完整往返），**导入时忽略原 YAML 注释**且限制 ≤512KiB/64 层嵌套；`BoundAgent` 的 `host` 是**主机亲和约束**（指定非本机主机名时拒绝在当前主机执行），Aster 尚无跨 Server RPC 工作流派发，因此不支持真正把一个节点调度到另一台机器执行；节点“权限模式”通过 `Step::Approval` 审批步骤与项目/设备授权表达，没有单独伪造 permission 字段。
- **项目多根与项目级配置**：多根额外目录仅开放**只读文件浏览/读取/查找**（写入、Git 写、终端仍严格限项目主根，保证沙箱安全）；`skills_restricted` 在 `UseSkill` 调用入口强制白名单（在 prompt 中直接让模型手写技能文本不受此开关约束）；工作树 `init_command` 由项目管理员配置、在 worktree 目录执行。
- **服务端 Bot**：主电脑支持**绑定主机名亲和**（不在绑定主机时拒绝执行）与本地限制，**不包含跨设备云迁移 Bot 身份/记忆**；渠道页对飞书/Slack 等外部 IM 如实显示需对应渠道插件（未接入外部 IM 网络协议）；导出 zip 覆盖身份、记忆、会话记录与工作区普通文件，删除前由桌面端确认本地落盘成功再执行删除。
