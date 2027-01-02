# 验证记录

## 当前：S130 五大缺口补齐与全量回归（2027-01-02）

统一环境：干净 PATH（含 node、排除 mise shims），`CARGO_BUILD_JOBS=3`；`qa-desktop` 二进制在 `/var/tmp/aster-bin-final`（0755）；所有代码改动未提交，`HEAD` 保持 `589da4d`，`stash@{0}: autostash` 未动。本轮新增测试后全工作区 **1126 passed / 0 failed / 4 ignored**。

|验证项|最终实测结果与证据|
|---|---|
|全工作区 Rust 测试|`cargo test --workspace --locked` → **35 个测试目标，1126 passed / 0 failed / 4 ignored**，退出码 0；日志 `target/night/gap5-ship-ws-test.log`（备注：既有 `discovery` 的 `VERSION_TIMEOUT=500ms` 版本探测在多套件并发高负载下偶发读空版本字符串，单独运行与立即重跑全量均通过）|
|严格 Clippy 与 diff|`cargo clippy --workspace --all-targets --locked -- -D warnings` → 退出码 0、零警告（`target/night/gap5-ship-clippy.log`）；`git diff --check` → 退出码 0|
|29 个 Xvfb 桌面场景|`python3 scripts/qa-desktop.py --bin-dir /var/tmp/aster-bin-final --jobs 1` → **Summary: 29/29 passed; 0 failed**（含 `access` 权限授予与撤销、`harness`、`browser-nonroot` 等），日志 `target/night/gap5-ship-qa29.log`|
|6 个独立 parity 脚本|`workbench_parity` 13/13（RC=0）、`project_parity` 7/7（RC=0）、`keyboard_parity` 4/4（RC=0）、`usage_parity`（RC=0）、`harness_parity` 5/5（RC=0）、`package_config`（RC=0），日志 `target/night/gap5-ship-*.log`|
|五大缺口 9 组真窗口 CUA（同一隔离实例一次通过）|隔离 Server/Desktop + AccessKit AT-SPI + XTest 键鼠 + 放大 OCR + 后端 RPC/SQLite/本地文件断言：**9/9 PASS（RC=0）**，报告 `target/night/gap5-cua/gap5_cua_final_report.json`；覆盖：①Cron 未来三次预览与创建持久化；②Bot 14 子页遍历与导出 zip 落盘校验后删除；③MCP 高级 env 0600 私有文件与 DB 无明文及移除清理；④公共市场同步/安装远端技能与离线黄条；⑤CLI 导入对话框与源文件字节不变；⑥LLM HTTP 审计面板与后端明细；⑦侧栏多选批量归档与项目配置持久化；⑧Feature 工作台审批与 Rerun；⑨工作流门禁、Ctrl+F `1/3` 计数与 scope 实时计数。截图归档 `docs/screens/gap5-cua/`（14 张图 + `manifest.json`），可复现脚本 `/tmp/aster-cua-lab/launcher_gap5.py` 与 `cases_gap5_final.py`|
|独立代码审查与修复|只读 reviewer 报告 `subagent-artifacts/5f428125-b6d8-4214-a524-ebbc2231e257_reviewer_output.md`：无 P0；8 个 P1 与关键 P2 全部由主线程修复并补回归测试（Enable 按预设恢复、tick SAVEPOINT 隔离与后台不退出、CLI `spawn_blocking`、Rerun 门禁与 Approval 屏障、YAML 深度上限、OAuth SSRF 与刷新单飞互斥、侧栏无效按钮移除、MCP 网关 fail-closed、Feature 旁路守卫与角色守卫、项目技能白名单接入 `UseSkill`、公共市场同步后自动刷新 `Catalog` 等）|

## 历史：S129 Kettu CUA 对照补齐与全量回归（2027-01-01）

统一环境：干净 PATH `/root/.cargo/bin:/usr/local/bin:/usr/bin:/bin:/root/.local/share/mise/installs/node/26/bin`（含 node、排除会联网拉版本的 mise shims），`CARGO_BUILD_JOBS=3`；QA 二进制复制到 `/var/tmp/aster-bin-final`（0755，供 nobody 用户场景穿越执行）。所有测试在仓库未提交工作区的同一份最终源码上运行。

|验证项|最终实测结果与证据|
|---|---|
|全工作区 Rust 测试|`cargo test --workspace --locked`：**31 个测试目标，956 passed / 0 failed / 4 ignored**，退出码 0；日志 `target/night/final-ws-test.log`|
|严格静态检查|`cargo clippy --workspace --all-targets --locked -- -D warnings` 退出码 0（`target/night/final-clippy.log`）；`git diff --check` 退出码 0|
|29 个 Xvfb 桌面场景|`python3 scripts/qa-desktop.py --bin-dir /var/tmp/aster-bin-final --jobs 1` → **Summary: 29/29 passed; 0 failed**（含 `git-push`、`studio`、`studio-ssh`、`harness`、`tools`、`models`、`files`、`providers`、`browser-nonroot`），日志 `target/night/qa29-serial-final.log`，截图在 `target/qa-screens/`|
|工作台与专项 parity（独立 Xvfb 真窗口）|`workbench_parity.py` 13/13（`target/night/wb-parity6.log`、`target/night/workbench-parity-final6`）；`harness_parity.py` 5/5（`HARNESS_PARITY_OK`，本地 registry fixture 安装 Pi 7.8.9 与慢速 8.0.0 更新取消回滚，`target/night/harness-parity-final4.log` 与 `target/harness-parity/report.json`）；`keyboard_parity.py` 4 项（`KEYBOARD_PARITY_OK`）；`project_parity.py` 7 项（`PROJECT_PARITY_OK`）；`usage_parity.py`（`USAGE_PARITY_OK`）；`package_config.py`（`Ran 3 tests ... OK`）|
|Aster 新功能真窗口 CUA|自启隔离 Server/Desktop + AccessKit AT-SPI 点击 + XTest 输入 + `chi_sim+eng` OCR + RPC/SQLite/`prefs.toml` 断言，逐项实测：布局/显隐/恢复默认与落盘、会话宽度、测试提醒与 15s 停留时长、浏览器清除确认、即时重新编辑与放回、消息 scope 全宽结果与 Enter 打开、ACP 20% 上下文按钮与弹层数值、并行/Repeat 模板保存即运行（`ran_exactly_saved_wf=true`）、Board 第 9 卡与 `回到对话`、MCP UI 添加自动发现 `echo` 并移除。截图见 `docs/screens/parity-*.png` 与 `target/night/aster-cua/`|
|测试定位器适配说明（未放宽业务断言）|`tests/desktop.py` 的 `文件变更历史` 菜单项改按菜单文字带定位；`tests/workbench_parity.py` 比较静态 ROI 前等待上一轮 6s toast 过期；`tests/harness_parity.py` 更新为 `589da4d` 后目录文案并以卡片唯一 `RPC` 标题定位 Pi 卡|

## 历史：S128 Harness 目录页重排（2027-01-01）

|验证项|当前实测结果与证据|
|---|---|
|Rust 与静态检查|`cargo test --workspace --locked --no-fail-fast`、全工作区 Clippy `-D warnings`、`cargo fmt --all --check`、`git diff --check` 全部通过；Desktop **587 passed / 0 failed / 1 ignored**|
|Harness 行内容|新增 `agents::catalog_tests`：来源与安装方式只来自真实数据（路径含专用目录才算 Aster 安装、包不在白名单就没有 npm 安装方式）；未检查过不显示任何版本结论；可安装入口只对白名单包出现|
|真实窗口|`scripts/qa-desktop.py --only ^harness$` 通过：安装策略与提示详情、Agent/Harness 详情往返、仅过滤未安装、空态清除、Claude 与 Pi 重扫增删、深色 560×700；截图 `target/qa-screens/harness/harness-light-1240x820.png` 与 `harness-dark-560x700.png`|
|旧窗口场景|`scripts/qa-desktop.py --jobs 3 --ssh`：**29/30**；`browser-nonroot` 在并行负载下偶发失败，单独运行与三次并发均通过，属既有负载抖动|

## 历史：S127 拆分“添加 Agent”与“模型服务商”（2027-01-01）

|验证项|当前实测结果与证据|
|---|---|
|Rust 与静态检查|`cargo test --workspace --locked --no-fail-fast`、全工作区 Clippy `-D warnings`、`cargo fmt --all --check`、`git diff --check` 全部通过；Desktop **584 passed / 0 failed / 1 ignored**|
|两个入口互不越界|组件测试 `the_two_entries_never_offer_each_other` 断言 Agent 表单没有扫描/读取模型、有“选择程序”且类型固定为 ACP；模型服务商表单没有程序且类型固定为 Chat；`editing_routes_to_the_entry_that_owns_the_profile` 断言编辑按已存类型路由|
|真实窗口|`scripts/qa-desktop.py --only ^providers$` 通过：Agent 入口 OCR 断言出现“可执行程序”且不出现“服务地址 / 读取模型”，随后模型服务商入口完成添加、改地址被拒、清除密钥、改模型、真实流式对话；截图 `target/qa-screens/providers/agent-form.png` 与 `provider-form.png`|
|旧窗口场景|`scripts/qa-desktop.py --jobs 3 --ssh`：**30/30 passed / 0 failed**|
|独立真窗口|`workbench_parity` 13 项、`harness_parity` 5 项、`keyboard_parity` 4 项、`project_parity` 7 项、`usage_parity` 全部通过|

## 历史：S126 能扫描就不让用户填、入口与语义收敛（2027-01-01）

|验证项|当前实测结果与证据|
|---|---|
|Rust 与静态检查|`cargo test --workspace --locked --no-fail-fast`、全工作区 Clippy `-D warnings`、`cargo fmt --all --check`、`git diff --check` 全部通过；Desktop **582 passed / 0 failed / 1 ignored**（本轮新增 66 项组件/单元测试）|
|自动扫描与默认值|新增本机模型服务扫描、模型自动填充、推理强度芯片、已发现 Harness 预填、工作树名称预填、终端可读名称、主机/设备名建议、Later 与定时任务数值+单位等，均有组件或单元测试；扫描只用回环候选且不带鉴权，远程地址仍需手填|
|旧窗口场景|`scripts/qa-desktop.py --jobs 3 --ssh`：**30/30 passed / 0 failed**，含 non-root 浏览器与 Studio SSH；因本轮布局变化更新了 `providers` 与 `overview-actions` 的控件坐标，断言未删除或放宽|
|独立真窗口|`workbench_parity` 13 项、`harness_parity` 5 项、`keyboard_parity` 4 项、`project_parity` 7 项、`usage_parity` 全部通过|
|稳定性修复|Harness fixture 改为写临时文件后 rename，连续 5 次 `cargo test -p aster-runtime` 均为 38 passed（此前并行时偶发 `ETXTBSY`）；QA runner 清理前结束场景进程组，不再出现 `ENOTEMPTY`|
|尚未覆盖|MCP 参数仍可能退回手写 JSON、Git 分支/远端与 PR 仍需手填、远程项目根目录仍需手填、总览“等待处理”仍需先切筛选、收件箱批量操作仍缺失；这些需要协议或更大范围改动，本轮未做|

## 历史：S125 工作台深度对齐续作检查点（2027-01-01）

本段记录当前续作检查点的实测证据；未实现的跨主机、动态编排和外部平台能力不在本次完成口径内。

|验证项|当前实测结果与证据|
|---|---|
|Rust 与静态检查|合并快照 `cargo test --workspace --locked --no-fail-fast`、全工作区 Clippy `-D warnings` 通过；Desktop **516 passed / 0 failed / 1 ignored**。Server runtime **111 passed / 2 ignored**、Storage **47**、Runtime **38**、Protocol **17**，冻结 Git 配置与整轮恢复覆盖 Execution **20**；最终变更稳定后仍须统一复跑|
|工作台真实 X11|`tests/workbench_parity.py --out target/parity-current-13`：**WORKBENCH_PARITY_OK (13 checks)**；含双轮、分支、审批允许/Esc 拒绝、设置主题、Bot、窄窗及 Ctrl+K 搜索工作流并实际运行|
|逐轮用量真实 X11|`tests/usage_parity.py --out target/usage-parity-main`：**USAGE_PARITY_OK**；两轮 26/42 Token、各自缓存与无价格、最近回合 42 对会话合计 68、未知窗口/cache-write，Desktop 重启后仍仅两条 UsageUpdated，证据在 `target/usage-parity-main`|
|Harness 真实 X11|`tests/harness_parity.py --out target/harness-parity-final`：**HARNESS_PARITY_OK (5 assertions)**；本地 fixture 精确安装 Pi 7.8.9、展示 Downloading/Verifying、重扫及取消 8.0.0 后保持不变，证据含 `report.json` 和逐阶段截图；未访问真实 registry|
|项目设置中心|动态项目改名/换根/移除、真实权限、worktree 选项与草稿隔离已接入；Desktop 516、Server 111、Storage 47 相关测试通过，独立 reviewer 确认 expected_root、Viewer、worktree 绑定和移除不删 checkout 无问题；真实 X11 **7 项检查通过**（`target/project-parity`），多目录/项目级 Skills/MCP/初始化脚本未实现|
|键盘审批真实 X11|`tests/keyboard_parity.py`：连续两次 **KEYBOARD_PARITY_OK (4 assertions)**；三线程按序循环、popover/select 防误触、精确允许/拒绝、处理后下一项及持久 ACP 不升级，证据在 `target/keyboard-parity`，含 report、决定日志与 11 张截图|
|Kettu 逐页 CUA|25 个设置分类及主会话/工作流已有走查；新增 40 组 PNG/JSON/TXT 覆盖一级页面和右侧 8 工具页，两份独立 reviewer 复核通过。终端、网页、侧聊、文件、Git diff、产物版本 2、请求详情均有行为断言；见 `target/desktop-tour/kettu/tour2.log` 与 `tour2-evidence-addendum.md`。`create_artifact` fixture 直接调用失败保留为 MISS，HTML 导入/编辑路径通过|
|真实 Pi 与 MCP|`tests/pi_rpc_local_provider.py`：**REAL_PI_RPC_E2E_OK**；`tests/pi_gateway_local_provider.py`：**REAL_PI_GATEWAY_E2E_OK**；`tests/mcp_http.py` 通过；均使用本地假模型，不消耗外部额度|
|其他|`tests/package_config.py` 3 项通过；临时 sshd 在 `/var/tmp` 下经真实 OpenSSH `-W` 公钥认证与 HTTP 探针通过，未修改系统权限；表格 6 项组件测试覆盖放大、Markdown/CSV 特殊字符与显式路径导出|
|Release 与分发|`cargo build --release -p aster-desktop -p aster-server -j2` 完成；Release **WORKBENCH_PARITY_OK (13 checks)**；`embedded_release_smoke.py` 在 target/release 与 AppImage 解包后均通过；DEB、Pacman、AppImage 位于 `dist/S125`，SHA-256 已写入 `SHA256SUMS`|
|尚未关闭|Git 特殊 filter 子节与最终快照→spawn 竞态已改为 shadow `GIT_DIR` 冻结配置；Execution 20、Server Git 7 通过，独立 reviewer 确认 P0/P1/P2 全部关闭，多值/特殊字符序列化与秘密脱敏回归无剩余问题；项目设置中心核心、独立审查与 7 项真实 X11 已通过；跨待办键盘核心与 X11 已通过；旧场景最终组合回归 **30/30 passed / 0 failed**，含 non-root 浏览器与 Studio SSH；统一日志 `target/desktop-tour/final-qa-30-rerun.log`，汇总 `target/qa-logs/summary.json`；真实 npm registry/OAuth、跨主机、动态 Orchestra、通用 Computer Use、真实供应商和其他 OS/移动真机仍未验收|

## 历史：S124 Agent/Harness 页面与操作逻辑（2027-01-01）

Kimi 3.2 Flash 子代理分别完成 Kettu 源码规范、Aster 差距审计、实现和独立复审；主线修复跨详情返回栈并统一复验。未执行真实 Harness 安装、更新或外部账户操作。

|验证项|命令 / 方式|实测结果|
|---|---|---|
|全工作区测试|`cargo test --workspace --locked --no-fail-fast`|rc=0；Desktop **470 passed / 0 failed / 1 ignored**，其余 crate 0 失败；含实例行/卡键盘打开、详情返回焦点、跨类型返回栈、只过滤未安装、离线快照、权限、深链、重复刷新和 560×700 深色边界|
|格式与静态检查|`cargo fmt --all --check`、`cargo clippy -p aster-desktop --bin aster-desktop --tests --locked -- -D warnings`、`git diff --check`|全部通过|
|Harness 真窗口 X11|`cargo build --locked -p aster-desktop -p aster-server` 后运行 `xvfb-run -a -s '-screen 0 1440x960x24' python3 tests/desktop.py --harness`|rc=0；`PASS: Harness install policy and hint details, agent/Harness detail round-trips, uninstalled-only search and empty clear, Claude and Pi rescan add/remove, dark 560x700`；后端版本、路径、Agent 清单和重扫断言保留|
|真实操作覆盖|同上|已安装/未安装详情与返回、安装提示政策、只过滤未安装且已安装区域不变、空态清除、Claude 添加/移除、Pi 删除/恢复、空实例页、深色紧凑截图|
|Release 构建与 Harness 复验|`cargo build --release --locked -p aster-desktop -p aster-server -j2`；`PROFILE=release ... tests/desktop.py --harness`|构建 rc=0；Release 同一完整 Harness 场景 rc=0|
|内嵌主机与 AppImage|`tests/embedded_release_smoke.py --bin-dir target/release`；解包 `dist/S124` AppImage 后重跑|两者均 `EMBEDDED_RELEASE_SMOKE_OK agents=['codex-app', 'codex-cli', 'pi']`；0600 凭据与退出关停通过|
|Linux 安装包|`cargo packager --config Packager.toml --formats deb,pacman,appimage --out-dir dist/S124`|DEB、Pacman、AppImage 均生成；SHA-256 校验通过|

S124 未实现真实安装/更新执行与进度、账户 OAuth 或套餐数据。当前仅展示真实探测结果、安装提示、路径复制和重新加载环境/刷新状态；不以 UI 外观宣称具备这些外部能力。

## S123 三方对比、交互与稳定性收敛（2027-01-01）

环境同 S122。调研、编码和复审由多个 Kimi 3.2 Flash 子代理并行完成，主线统一复跑测试并处理真实窗口差异。

|验证项|命令 / 方式|实测结果|
|---|---|---|
|全工作区 Rust 测试|`cargo test --workspace --locked --no-fail-fast`|rc=0；Desktop **463 passed / 0 failed / 1 ignored**，Server **101 passed / 0 failed / 2 ignored**，Storage **46 passed**，Runtime **32 passed**，Execution **11 passed**，其余 crate 均 0 失败|
|Clippy 与格式|`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo fmt --all --check`、`git diff --check`|全部通过|
|新工作台真窗口 X11 E2E|`xvfb-run -a -s '-screen 0 1440x960x24' python3 tests/workbench_parity.py --out target/parity-final-verified`|**WORKBENCH_PARITY_OK (12 checks)**；弹层 ROI 开合、双轮、分支、审批允许、设置与主题、Bot 预览和立即运行、裸审批 Esc 拒绝、Ctrl+N 直输、560×700 窄窗均通过|
|Release 构建与真窗口|`cargo build --release --locked -p aster-desktop -p aster-server -j2`；以 `target/release` 运行同一 `workbench_parity.py`|构建 rc=0；Release **WORKBENCH_PARITY_OK (12 checks)**，截图在 `target/parity-release-s123`|
|Release 单包内嵌主机|`xvfb-run ... tests/embedded_release_smoke.py --bin-dir target/release`|`EMBEDDED_RELEASE_SMOKE_OK agents=['codex-app', 'codex-cli', 'pi']`；自动生成 0600 凭据，发现本机 Agent，退出后回环服务停止|
|Linux 安装包与 AppImage 复验|`cargo packager --config Packager.toml --formats deb,pacman,appimage --out-dir dist/S123`；解包 AppImage 后重跑内嵌主机冒烟|DEB、Pacman、AppImage 均生成；AppRun 权限修正后打包成功；解包二进制再次 `EMBEDDED_RELEASE_SMOKE_OK`|
|真实 Chromium CDP|以 `lunarstra` 非 root 身份、临时 HOME/TMPDIR 运行 ignored 浏览器单测|1 passed；导航、真实匹配计数与跳转、页面交互后重搜、输入、前进后退和多标签通过；临时文件已清理|
|旧窗口场景复验|依次运行 `tests/desktop.py --files`、`--git-push`、`--steer`|三者均 rc=0，原后端断言保留：文件撤销/重做内容、bare remote 精确 HEAD、同轮 steering 注入均通过|
|旧终端像素场景|`tests/desktop.py --terminal`|附加与画面阶段已迁移，尺寸自适应旧像素探针仍失败；未删除或放宽断言，不计为通过|
|HTTPS MCP 与真实 Pi 回环 E2E|`python3 tests/mcp_http.py`、`tests/pi_rpc_local_provider.py`、`tests/pi_gateway_local_provider.py`|全部通过；真实 Pi 使用本地假模型，不消耗外部额度；覆盖审批允许/拒绝、原生 session 恢复、7 个网关工具声明、产物落库/零产物、任务结束令牌 401|
|包配置|`python3 tests/package_config.py`|3 tests OK|
|ForkAt 上下文重建|`cargo test -p aster-server --test runtime context::fork_at_rebuilds_only_visible_prefix_for_next_agent_turn -- --exact`|通过；分支下一轮包含选中前缀和新提示，不包含父会话后续轮标记，父会话历史不变|

S123 新增 `docs/WORKBENCH_COMPARISON.md`，记录三方功能/UI 差异与尚未实现能力。其后 ACP 持久与多范围选项已接入协议和 UI，跨入口真窗口及真实供应商规则仍需另验；通用 Computer Use、公共远端市场、动态 Orchestra/并行 lane、跨主机聚合和全平台真机验收仍按文档列为独立后续范围。

## S122 Kettu 工作台与 Agent 工具网关（2027-01-01）

环境：Ubuntu 26.04 x86_64、Rust 1.100.0。主仓测试统一使用独立 `CARGO_TARGET_DIR=/var/tmp/aster-main-target`，避免并行 worktree 共用默认 `target` 覆盖测试二进制。所有 Pi 模型测试均指向回环本地假模型服务，不消耗外部云端额度。

|验证项|命令 / 方式|实测结果|
|---|---|---|
|全工作区 Rust 单测与集成测试|`cargo test --workspace --locked`|rc=0 全绿；Desktop **407 passed / 0 failed**（1 项原有 ignored），Server **100 passed / 0 failed**（2 项 ignored），Storage **46 passed / 0 failed**，Runtime **28 passed / 0 failed**，其余 crate 套件均 0 失败|
|全工作区 Clippy 严格告警|`cargo clippy --workspace --all-targets --locked -- -D warnings`|rc=0 通过|
|Release 构建|`cargo build --locked --release -p aster-desktop -p aster-server -j2`|rc=0；`aster-desktop` 与 `aster-server` 均为本轮新生成的优化二进制|
|代码格式|`cargo fmt --all` / `cargo fmt --all --check`|已格式化并检查通过|
|包配置校验|`python3 tests/package_config.py`|3 tests OK|
|HTTPS MCP 与审批安全|`python3 tests/mcp_http.py`|PASS（HTTPS MCP、JSON/SSE、两种协议版本、审批绑定、过期、防重放、输出校验、令牌轮换）|
|真实 Pi RPC E2E|`ASTER_SERVER_BIN=... python3 tests/pi_rpc_local_provider.py`|`REAL_PI_RPC_E2E_OK`：允许执行、拒绝执行、原生 session 恢复复用上一轮工具结果|
|真实 Pi 工具网关 E2E|`ASTER_SERVER_BIN=... python3 tests/pi_gateway_local_provider.py`|`REAL_PI_GATEWAY_E2E_OK`：默认无 `[access.pi]` 配置时 `--tools` 同时包含内置工具与 `mcp__aster__*`，真实 Pi 声明网关与内置工具并由运行时权限门按档位放行/审批；批准分支产物落库且任务结束后令牌返回 401；拒绝分支零产物且 Pi 收到 `isError`|
|新工作台真窗口 X11 E2E|`xvfb-run -a -s '-screen 0 1440x960x24' python3 tests/workbench_parity.py --bin-dir ... --out ...`|`WORKBENCH_PARITY_OK (8 checks)`：XTest 真实键鼠 + 独立 ACP fixture（回显每轮不同标记、真实 `session/request_permission` 往返）+ 后端 RPC 断言 + 色板像素断言|
|Release 单包内嵌主机冒烟|`xvfb-run -a -s ... python3 tests/embedded_release_smoke.py --bin-dir ...`（不设 `ASTER_URL`/`ASTER_TOKEN`）|`EMBEDDED_RELEASE_SMOKE_OK agents=['codex-app', 'codex-cli', 'pi']`：自动建 `host.toml`/`host.token`（权限 0600）、进程内 Server 提供鉴权 RPC 并发现本机 `pi`/`codex`；Desktop 退出后回环端口停止服务|
|Release 优化版工作台 E2E|同上，使用 `cargo build --release` 二进制|`WORKBENCH_PARITY_OK (8 checks)` 在 release 优化二进制上再次全绿|
|CUA 界面与键盘走查|隔离 Xvfb `:778` 实验台 + `cua-driver` 鼠标键盘与截图|走查浅色/深色首页、项目弹层、模型弹层、`+` 菜单、双回合会话、审批放行、右侧 8 卡启动台与文件/任务标签、总览/收件箱切换、产物 6 起步卡、定时任务模板、市场、用量仪表盘、设置快捷键录制 `Ctrl+Shift+Y` 与恢复默认、深色命令面板中文输入「浅色」过滤并执行；截图归档至 `docs/screens/parity-*.png`|

`tests/workbench_parity.py` 覆盖的 8 组检查：
1. `Ctrl+N` 直达草稿、项目选择弹层打开与 Esc 关闭、浅色画布像素。
2. 首页 Composer 输入并点击发送，自动创建真实会话，第 1 轮回复包含当前提示词回显标记。
3. 同会话发送第 2 条消息，后端出现第 2 轮且返回第 2 轮专属回显标记，滚轮小步上移可看到第 2 轮用户气泡与上文分界。
4. 在第 1 轮回复处选择「从此轮分支」，新会话只复制该轮已完成前缀且生成新任务 ID，原会话仍保留两轮。
5. 会话页 `Ctrl+K` 命令面板、`Ctrl+Shift+J` 右侧工具启动台（校验插画终端卡区域对比度）、`+` 菜单的真实按键开合。
6. 预置 `session/request_permission` 审批会话，经 `Ctrl+K` 输入唯一 ASCII 标题回车跳转，点击「允许一次」后 Agent 收到 `allow-once` 并继续执行至 `completed`，输出包含放行专属标记 `PARITY_ALLOW_OK`。
7. 侧栏总览与收件箱同位切换、设置页快捷键与外观页点击切换深色/浅色，验证画布亮度阈值往返符合色板。
8. 机器人角色配置按主机持久化；任务预览只填入目标会话 Composer，不进入偏好文件，也不提前创建任务。

### 旧版固定像素脚本状态（如实记录）

- `tests/desktop.py` 内多数历史场景将旧版界面的固定坐标、像素色带和行底色块写死在探针中（例如总览卡片按 `y=480..515` 色带计数、点击旧版顶栏文件/Git 按钮坐标、按 Composer 固定纵坐标识别边框）。
- 本轮工作台重构后用 `scripts/qa-desktop.py --bin-dir ... --jobs 4` 实测 29 个非 SSH 场景：**仅 `--access` 原样通过（1/29）**，其余 28 个在旧坐标/像素探针处超时或报 `missing composer` / `inbox rows=0` 等断言失败。这些失败反映测试探针仍对准旧 UI 几何，不应被误报为通过。
- `scripts/qa-desktop.py` 已升级为支持 `--jobs` 并发、每个场景独立 staging 目录与独立截图归档（`target/qa-screens/<name>/`），便于后续逐项重标定。在旧脚本像素坐标完成重标定前，新工作台的 X11 回归证据以 `tests/workbench_parity.py`、407 项 Desktop 单测和 CUA 实机走查为准。

---

## 历史记录（2026-12-28 至 2026-12-31）

自 2026-12-30 起，Android、iOS、HarmonyOS 的源码、脚本和 CI 分别位于 Aster-Android、Aster-iOS、Aster-HarmonyOS。本文保留历史证据；其中的移动端命令应在对应独立仓库执行，最新结果以各仓库 Actions 为准。

历史命令的仓库归属：Aster-Android 包含 tests/android-jvm、mobile_fixture.py、android_ui.py 与 smoke.sh；Aster-iOS 包含 UITests/RemoteUITests.swift、integration.sh；Aster-HarmonyOS 包含 scripts/open-harmony.py 与 tests/harmony-contract.mjs。下文旧 `apps/android/*` 等路径只作历史标识，不要到主仓寻找。

按开发批次记录，首轮覆盖范围只适用于对应提交。最新结果见[本轮交付](DELIVERY.md)和[验收表](ACCEPTANCE.md)。

Ubuntu 26.04 x86_64，Rust 1.100.0。cargo fmt --all --check、cargo clippy --offline --locked --workspace --all-targets -- -D warnings、cargo test --workspace --locked --offline --all-targets、cargo build --release --locked --workspace 通过。cargo tree 的 normal 边中 Server 无 CPUI 和 Desktop，Relay 服务无执行和存储 crate。

|验证项|实际覆盖|结果|
|---|---|---|
|disconnect_replay_and_fork|临时 TCP Server、错误令牌、重复 UUID、断线期间命令完成、游标、改名和 Fork|通过|
|approval_is_single_use_and_survives_client_change|独立 Python ACP 测试进程、跨客户端同意与拒绝、重复决定|通过|
|independent_sessions_and_cancellation|会话内排队、另一会话独立完成、两种取消和超时|通过|
|crash_marks_interrupted_and_runs_queue_once|数据库独占、杀死 Server、重启、在途标记和排队恢复|通过|
|theme_virtual_sessions_and_prompt_dispatch|CPUI 测试窗口、万条会话可见范围、主题、切换、改尺寸、发送动作|通过|
|tests/relay.py|独立 Release 进程、临时双向证书、设备白名单、中继下线和重连|通过|
|Xvfb|CPUI X11 窗口显示本机 Server 的 uname -sr 结果|通过|
|cargo-packager 0.11.8|JSON Schema 验证，deb、AppImage、pacman 生成，检查 DEB 归档内许可证|通过|
|Docker|本机两个 Linux 镜像构建|通过|

测试进程只在 tests 下使用。本节仅记录首轮测试。后续真实 Codex、移动平台和安装包结果见下文及 [交付记录](DELIVERY.md)。正式系统服务安装、旧版 glibc、签名和长时间运行仍待验收。TCP 回环和 Xvfb 需允许创建 socket。

[首轮 CI](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52322041683) 中 Linux x86_64 和 aarch64 服务构建、Relay 实验和 Docker 均通过，Linux 桌面打包通过。[Android 调试构建](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52323884724) 已生成 APK 和 AAB 并下载检查。原生工程加入后 apps/* 导致 Cargo 误读 Android 为 Rust 包，改为显式列出 apps/desktop、apps/server、apps/relay，并重跑本机格式、Clippy 和测试通过。

## 工作区增量

该批次 8 项 Rust 测试全部通过。scoped_files_and_real_git 覆盖关闭能力时的拒绝、相对路径、绝对路径、父目录、外部符号链接、目录、读取、真实 Git init/add、状态和暂存 Diff。pty_reconnect_resize_and_replay 建立真实 PTY，检查另一个 Session 无权改尺寸，重连发送 stty size 并重放输出。workspace_tabs_dispatch_session_scoped_requests 检查 CPUI 标签和新建终端发出的请求。中继测试还验证 /healthz 和 /metrics。最终 Linux AppImage 在独立 Xvfb 通过 --appimage-extract-and-run 启动并显示服务数据。

首轮 Windows x64 NSIS 和 MSI 打包成功并取回，文件格式核对通过。该版本早于工作区接口。macOS ARM 任务遇到 GitHub 托管容量限制，新增 Intel Mac 矩阵和模拟器任务。

## 版本 4009bd4

[跨平台作业](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52327832052) 的 Linux 桌面、Windows x64 桌面、Linux x86_64 和 ARM64 服务四个作业已通过。Windows-GNU 桌面目标本机 cargo check 也通过。CI 的 NSIS、MSI、DEB、AppImage、Arch tar.gz 与 PKGBUILD、两种架构的服务二进制已取回 dist/4009bd4。连同 Android 调试产物共生成并复核 14 个文件的 dist/SHA256SUMS。清单用于本机一致性检查。该批次未验证更新签名，后续工具验证见 S37。

[iOS Intel 模拟器任务](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52325256668) 未能获取托管 Runner，被平台取消。未产出 IPA。该次仅检查 HarmonyOS JSON 文件，后续 OpenHarmony 编译见 S50。

## Agent、配对与文件审批增量

本轮 `cargo fmt --all --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo test --workspace --locked` 和 `git diff --check` 通过，共 14 项 Rust 单元/集成测试。`python3 tests/relay.py` 使用 Debug 服务进程通过。

|验证项|实际覆盖|结果|
|---|---|---|
|finds_only_requested_executable_agents|PATH 中仅发现请求的 ACP 可执行文件，忽略无执行权限和未知项|通过|
|migrates_v1_and_interrupts_unfinished_writes|v1 数据库迁移到 v2，重启中断未执行审批|通过|
|acp_file_callbacks_use_workspace_approval|独立 ACP 进程、能力协商、绝对路径、按行读取、审批后写入|通过|
|file_edits_require_current_content_and_one_time_approval|权限关闭、旧内容不匹配、拒绝、允许、重复决定、审批期间外部修改|通过|
|device_pairing_code_expires_and_revocation_is_live|非法证书、六位短码、五次错误失效、重新登记、确认与撤销|通过|
|file_editor_requests_save_and_dispatches_current_approval|真实 CPUI 多行输入、保存请求、原内容和审批 ID|通过|
|tests/relay.py|未登记证书拒绝、在线短码确认、Relay 断线恢复、撤销后新连接拒绝|通过|

S13–S16 未调用真实供应商模型或账号。自动发现只验证可执行文件，不能据此声明 Claude、Codex 或 Gemini 的当前线上版本全部兼容。配对验证的是管理员登记已签发证书，不包括未认证扫码自助入网；撤销验证新连接，不包括定向切断已有流。

S17–S18 在本机通过 runtime 的 unique_device_roles_token_rotation_and_live_revocation、invalid_attempts_expire_device_invite 和 tests/relay.py。覆盖证书长轮询主动断流、无证书设备经 TLS 领取凭据、禁止主令牌走无证书 Relay、邀请重放与失败五次、令牌撤销及轮换。

S19–S22 本地通过 runtime 的 board_priority_search_branches_trash_and_inbox 和 native_context_and_usage_across_structured_protocols，后者为协议夹具。单独执行 python3 tests/live_agent.py，使用本机已登录的 Codex CLI 0.180.0、临时空目录、只读和 ephemeral 模式，固定算式回复与用量读取通过。此用例会消耗账户用量，不在 CI 默认运行。Claude 真实服务、供应商重启续接仍需联调。

S23–S24 本地通过 bounded_search_create_upload_download_and_remove 和 approved_git_rechecks_index_and_manages_worktrees。临时真实仓库测试覆盖内容变更拒绝、提交、切换分支、工作树创建与有未跟踪文件时拒绝移除。未联调托管仓库或执行远程推送。

S25–S27 本机运行 6 个 CPUI 测试、15 个 Server 集成测试、发现和存储测试及 TLS 中继脚本。tests/desktop.py 在 Xvfb 运行独立 Server 和 CPUI 客户端。已人工核对 1240×820 明暗主题、双会话、看板、终端和 720×545 审批，批准 README 修改后 Git 面板显示 AM。邀请链接解析和二维码位图生成有测试，实体摄像头扫码另计。

`cargo test -p aster-server --test runtime studio` 验证工作流审批重启、快照、幂等、暂停、拒绝分支、错误隔离、取消、写入冲突、批注隔离、密码验证与撤销。

在仓库根目录运行 `xvfb-run -a -s '-screen 0 1440x960x24' python3 tests/desktop.py --studio`，需先构建工作区。真实 Server、CLI 与桌面运行在临时目录，断言进入审批并仅生成一份产物，截图写入 target/screens。

扩展服务测试覆盖工具分页、参数拒绝、审批后定义变更、密钥环境隔离、拒绝执行、技能摘要与卸载、Webhook 限流与撤销、错过的周期合并。入口为 apps/server/tests/support/extensions.rs 和存储模块单测。

Node 26 运行 `node tests/harmony-contract.mjs`。读取实际 RemoteHost.ets，替换 NetworkKit 的传输为本机回环，在临时数据库上执行真实操作。没有加载 ArkUI，不能据此认定 TLS 或设备可用。

`online_backup_preserves_original_and_quarantines_restore` 和 `backup_restore_commands_copy_online_history_without_server_credentials` 验证在线复制、历史保留、凭据隔离、目标冲突及损坏文件拒绝。

S37 在 Linux 用 PROFILE=release python3 tests/update.py 启动本机 HTTPS，使用临时证书、OpenSSL Ed25519 密钥和 Rust 更新客户端检查有效包、签名改动、过期、路径、错误平台、降级、损坏和目标已存在。S38 用 python3 tests/service.py 在临时目录测试打包脚本的二进制替换与回退，systemctl 和 curl 使用测试替身，不影响主机服务。

在 2026-12-29 本机另以 systemd-run --user 启动独立临时单元，使用随机名称、回环端口、临时证书和隔离的 SQLite。仅把升级脚本的服务名、安装路径和 systemctl 作用域指向临时服务。Server 和 Relay 均完成正常升级。再以仅休眠的进程模拟启动成功但健康接口失效，脚本均恢复原文件并重新启动，核对字节和 HTTP 响应通过。临时单元已停止，未覆盖主机服务。生产 systemd 单元安装和数据库版本迁移另测。

S39 使用 [临时 SSH 联调流程](REMOTE_TESTING.md)，debug 和 release 都经过本机 OpenSSH 服务、真实客户端进程和独立 Server。中断两条通道后审批保持，重连后只生成一份产物。另有 SSH 别名与端口解析的拒绝用例。尚未验证跨公网延迟、多级跳板和不同平台的 OpenSSH 配置。

## 2026-12-29 预览回归

- 本机执行 cargo fmt --all --check、cargo check --workspace --locked --offline、cargo clippy --workspace --all-targets --offline --locked -- -D warnings、cargo test --workspace --offline --locked、cargo build --release --workspace --locked --offline。36 项 Rust 测试通过。cargo tree 的 normal 依赖中 Server 无 CPUI，Relay 无 Runtime、Execution 和 Storage。
- [桌面与服务流水线](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52416108927) 的 6 项验证及构建作业通过。主分支构建不触发标签发布。Linux x86_64 和 aarch64 服务跑过 HTTPS 更新、升级脚本、双层 TLS、设备撤销、中继故障期间跨角色文件审批以及 Docker 构建。Linux 桌面作业用 Xvfb 执行工作流审批。
- [原生客户端流水线](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52415934044) 的 Android、iOS 和 HarmonyOS 协议作业通过。Android 模拟器检查导航控件，iOS 模拟器检查启动与外观。人工复核原始截图，见[移动端说明](MOBILE_ARCHITECTURE.md)。
- 下载 11 份 Actions 归档逐一比对 GitHub SHA-256。检查 Windows EXE、MSI 和两份 DMG 的归档完整性，核对 macOS、Linux 服务及 iOS 模拟器程序架构。核对服务包脚本的可执行权限和真实目录，检查 Arch PKGBUILD 的 SHA-512。APK、AAB 和 iOS 模拟器 ZIP 均通过归档测试。
- 从预览 tar.gz 解出 Linux x86_64 的两个服务程序和更新工具。用包内程序重跑 tests/update.py 和 tests/relay.py 通过。在 Xvfb 分别以 DEB 和 AppImage 解包的桌面程序运行 tests/desktop.py --studio，再以 AppImage 解包程序执行 --studio --ssh，断开两条 SSH 通道后重新审批，验证产物只生成一次。未执行系统级安装或验证 FUSE 直接挂载。

## 会话上下文与桌面 · 2026-12-29

- S43–S45 在本地通过了 aster-context、aster-storage 与 apps/server/tests/support/context.rs。测试覆盖校验失败、记忆范围及并发修改、角色投影、重启后固定的输入、附件分支和下载、v6 快照恢复及损坏摘要。图像适配器用本地协议对端验证参数，不代表外部模型已识图。
- S46–S48 的 13 项 Desktop 测试通过。Xvfb 上运行 `python3 tests/desktop.py --context`，从界面选择工作区 Cargo.toml 和项目记忆，模拟 Ctrl+Enter，并核对任务记录和独立文本进程收到的标准输入。另跑 `--studio --ssh` 通过工作流审批、中途断开 SSH、恢复和生成文档流程。使用 1440×960 或更大的 24 位 X11 屏幕。

S49 由 `cargo test -p aster-execution` 覆盖跨包 UTF-8、ANSI 清屏之外的样式与光标处理以及网格容量回收。Server 真实 PTY 集成测试 `pty_reconnect_resize_and_replay` 验证清屏、中文、改尺寸、重连和退出后查询失败，`unique_device_roles_token_rotation_and_live_revocation` 验证查看者无权读取画面。

运行 `cargo build --locked -p aster-server` 和 `python3 tests/mobile_fixture.py check`，检验回环 HTTPS、真实 Server、临时工作区与 Android 独立测试工程。CI 在上传常规 APK 和 AAB 之后为测试副本按 [Android 网络安全配置](https://developer.android.com/privacy-and-security/security-config) 仅向 localhost 添加短期测试 CA。普通项目不引用该 CA。模拟器脚本用一次性本地测试身份操作原生界面，检查服务端任务、审批前后内容和 PTY 状态。测试用 /bin/cat 观察输入，未调用付费模型。

iOS 联调使用 XcodeGen 的独立 AsterUITests 目标。在常规模拟器应用上传完毕后，创建一次性 Simulator、仅向该设备添加测试 CA、仅向测试包写入临时身份。测试结束后删除设备及配置并导出指定截图。应用目标无需测试凭据。直接在 Xcode 跑该用例缺少测试环境时显式跳过。

## 原生客户端补充回归

- S50 用 `python3 scripts/open-harmony.py` 生成和读回 OpenHarmony API 23 的未签名 HAP，检查 ZIP 完整性、API、设备声明、应用标识、权限、主入口、资源和 Ark 字节码。未使用发布证书。详见[移动端构建说明](MOBILE_ARCHITECTURE.md)。
- S51 运行 `node tests/harmony-contract.mjs`，由 Node 代替 NetworkKit 网络调用，执行 ArkTS 生产请求封装和邀请解析。实际 Rust Server 处理配对申请、授权、记忆版本冲突、重复发送、摘要、审批、Git 暂存、PTY 画面和尺寸、撤销。这个测试不覆盖 ArkUI 运行时和系统密钥库。
- S52 先构建调试版 Server，运行 `gradle -p tests/android-jvm --project-cache-dir target/jvm-cache compileViews` 和 `python3 tests/mobile_fixture.py jvm`。使用 [Robolectric](https://robolectric.org/getting-started/) 4.18.1、Gradle 9.2.1 及独立 JVM 运行 Android 生产视图。三个测试验证 320 dp 夜间布局、无效邀请与附件、草稿去重及登录到重连终端的回环流程。测试证书仅置于单独测试进程的信任库。JVM 测量与 Android 模拟器截图独立取证。

S53 的 [Android 模拟器任务](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52499058074/job/162430368641) 通过。发送按钮位置、任务携带的记忆、审批前后文件内容、PTY 的 40 × 18 画面与关闭均有断言或服务端复核。截图见[移动端说明](MOBILE_ARCHITECTURE.md)。[OpenHarmony 构建](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52504002085/job/162432817314) 与 [JVM 联调](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52504002085/job/162433239117) 已在托管 Linux 环境复现。

S54–S56 已通过 `cargo test --workspace --locked`、`python3 tests/mcp_http.py` 和 `xvfb-run -a -s '-screen 0 1440x960x24' python3 tests/desktop.py --tools`。需先构建调试版 Server 与 Desktop。测试在隔离回环 HTTPS 上验证新旧版协商、服务端分页、JSON、分片 SSE、自定义 CA、令牌轮换、拒绝重定向、审批、注解变化、无效输出、会话失效及断线后不重复调用。工具页原始截图见[扩展说明](EXTENSIONS.md)。

工具调用的 X11 回归用例在独立浅色窗口内按按钮实测位置定位输入框和提交按钮，避免系统字体行高差异误点。它同时检查对端收到的参数、审批前零次调用、批准后仅一次调用，以及读取结果后的弹窗。

S57–S59 在 Linux 通过 Server、存储和 CPUI 测试。运行 `xvfb-run -a -s '-screen 0 1440x960x24' python3 tests/desktop.py --board` 会启动独立临时目录、Server 与 Desktop，检查置顶、单条已读、通过工作流通知答题、在第二版发布后从第一版评论跳转并解决批注。用量数据来自 tests/agent_events.py 的隔离测试对端。存储用例覆盖重启与两个身份、UTC 日界、未提供费用和零费用的差别。

Linux 桌面套件在独立 Xvfb 窗口进入 IsViewable 后才设置键盘焦点。看板批注和审批按钮的点击位置按可见面板测量，验证仍基于服务端记录。

S60–S62 本地运行 Android 的 compileViews 和 `python3 tests/mobile_fixture.py jvm`，4 项测试通过。测试控制器模拟主机批准，先检查重复邀请和待审批设备访问被拒，再让设备读取会话及操作文件，最后撤销并验证访问失败。用量图使用隔离的结构化测试进程，未对真实模型计费。

2026-12-30 的 [API 35 测试](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52605310167/job/162781854014)与 [JVM 回归](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52605310167/job/162781853920)均已通过。模拟器新增断开前台、恢复后回答、置顶顺序和用量明细断言。iOS 测试工作区预置独立 Agent 用量和待答工作流，检查通过后由控制程序核对答案和已读标志。

S63 运行 `node tests/harmony-contract.mjs`。测试不同身份的已读状态、失效节点提交拒绝、指定旧版本评论和解决、不同会话及缺失费用。运行 `python3 scripts/open-harmony.py` 后，脚本还要在最终 HAP 的 Ark 字节码中找到所有主要页面。该检查不能验证渲染和手势。

S64 使用同一条 Gradle 构建命令预取 Robolectric 所需的 API 35 镜像，校验 SHA-256，再离线解析 SDK。首次构建后可使用 `gradle -p tests/android-jvm --project-cache-dir target/jvm-cache --offline compileViews` 和 `python3 tests/mobile_fixture.py jvm`。本地 4 项已通过。iOS 任务改为校验并解压 [XcodeGen 2.49.1](https://github.com/yonaskolb/XcodeGen/releases/tag/2.49.1) 提供的通用包。

S65 使用 SDK 6.1.0.31 的 hap-sign-tool 完成调试描述文件和 HAP 签名、证书链核对、未授权包名、错误证书和数据损坏拒绝测试。S66 对 [Android 调试包](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52606919274/job/162787524173)运行 APK v2 与全量 AAB 签名检查，并验证不匹配的期望证书和注入的无签名文件无法通过。运行命令见[签名与发布前复核](SIGNING.md)。

S67 当时运行 `python3 tests/package_config.py -v`，4 项测试通过，包含 Developer ID 格式、Windows 时间戳、IPA 设备元数据、签名团队和描述文件有效期。移动配置拆出后，主仓当前只有 3 项桌面/单包检查（见 S108），不要把旧 4 项当作当前命令结果。两个桌面配置另在 Linux 交由 cargo-packager 0.11.8 读取并生成 DEB，未在本地使用组织身份签名。

[Android Release 签名测试](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52610535105/job/162799719637) S68 通过，实际使用 APK v3，逐条验证 AAB 载荷，并拒绝错误证书和修改过的包。同一提交的 [iPhoneOS 设备归档步骤](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52610535105/job/162799296314) S69 通过，SwiftUI 模拟器登录已到真实工作区。后续 XCTest 在系统弹窗遮挡下未完成，独立于 ARM64 归档结论。

### S70–S72 调度和进程

- `cargo test -p aster-server --test runtime agents::` 启动实际 Server 和本地 ACP 测试对端。覆盖两个客户端的版本竞争、权限、事件过滤、跨重启暂停、并发与其他 Agent 的独立执行、错误清单、取消后恢复队列。
- `cargo test -p aster-storage agents::` 构造 v8 数据库，检查旧评论版本、私有已读状态和序号上界。验证被取消的文件审批、旧回调和不同 Agent 的续接记录。
- Linux Xvfb 运行 `python3 tests/desktop.py --agents`，实际点击暂停、并发选择、恢复、停止与重启。分别核对第一个任务取消、第二个任务继续接受审批，截取[活动目录](screens/agent-fleet.png)和[窄窗深色布局](screens/agent-compact.png)。用例使用本地测试协议对端，不消费云端模型。

### S73–S74 移动调度

Android JVM 的 5 项测试在 Linux 连续三轮通过。每轮独立启动 HTTPS 测试主机，分别邀请只读和维护者设备并撤销。覆盖 320dp 深色的操作按钮、并发恢复默认值、控制对话框打开期间在其他连接修改策略、过期确认以及快速标记已读后打开历史评论。原生模拟器另由 tests/android_ui.py 操作。

`node tests/harmony-contract.mjs` 验证 ArkTS 的五种调度操作、事件、过期版本、降权和恢复权限。只替换 NetworkKit 的 HTTP 层。OpenHarmony 6.1.0.31 的 API 23 干净构建检查 AgentDirectory 字节码并以临时测试身份签名和验签。尚无鸿蒙设备界面验收。

### S75–S77 追加指令

`cargo test -p aster-server --test runtime steering::` 启动测试对端，覆盖半行输出和控制帧交错、连发、重复 ID、格式和大小、未协商、错误会话、等待审批、回执丢失、在线备份还原、进程重启、搜索及分支。Linux Xvfb 下 `python3 tests/desktop.py --steer` 实际点击[补充本轮](screens/steering-injected.png)，断言原任务收到单条 injected，任务总数仍为 1。未在第三方供应商的在线账户上测试此扩展。

### S78–S80 原生工作区

- [Android 模拟器运行 52655968710](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52655968710/job/162952673114) 在 API 35 点击暂停、调整上限和确认重启，核对服务端版本增长和启用状态。再测试固定会话、退到后台接收提问、用量、审批和终端。
- Android JVM 新增运行中补充指令用例，输入第二份草稿后等待上一条回执，并核对服务端任务数、注入内容和去重。
- 鸿蒙客户端请求通过临时设备访问真实 Server，验证降权后发送被拒、授权后送达及结束后按相同 ID 重试。ArkUI 构建与手机交互分开记录。

[旧版 XCUITest](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52653304825/job/162943574512) 已编译和归档。测试在点击会话和问题回答时遇到不可点击元素，看板截图仍有保存密码弹窗。新的 UI 测试在独立模拟器写入本机专用、限时的测试凭据，操作系统粘贴按钮并等到「连接工作区」启用后清空模拟器剪贴板。退出时再次清空。仍须完成后续业务操作和服务器断言才能记录通过。

### S81–S82 文件回调

`cargo test -p aster-server --test runtime acp_file` 的五项测试覆盖原文编辑、创建、拒绝、单次审批、冲突、父目录更换、链接、子目录搜索、越界、非文本、无请求 ID 及只读能力。对端进程检查成功和错误返回，并在非法请求后发出合法读取。完整工作区 74 项通过，另通过 Clippy、服务升级回退和鸿蒙传输回归。

### S83–S85

[Android API 35](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52658067271/job/162959519713) 登录独立主机，按 Agent 搜索会话，输入本轮补充，确认[已送达状态](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-steering.png)和原始任务输出。使用测试 ACP 进程。

`cargo test -p aster-server --test runtime discovery::` 给 Server 单独的 PATH，检查显式配置优先、Claude 多块增量与完整帧合并、忽略非主会话文本及工具内容。工作区 76 项测试和 Clippy 通过。未在真实 Claude 账户上验收。

`python3 tests/live_agent.py --discover` 在已登录的 Linux 主机使用 Codex CLI 0.180.0 完成一次真实模型请求。临时空仓库、只读模式，核对 47 × 83 的输出和非零用量。只在允许调用模型并使用额度的主机手动运行。

### S86–S88 Codex app-server

本机 `python3 tests/live_agent.py --app-server` 在临时空 Git 仓库中以只读策略完成一次真实 Codex 0.180.0 回合，验证回答、模型名和非零用量。未要求在线模型执行文件或外部命令。

`cargo test -p aster-server --test runtime codex_app::` 的四项测试使用隔离的 stdin/stdout 对端，覆盖通知抢先、分帧追加、线程混入、拒绝与未知回执、原生续接、用量重复、作用域不符、策略不符、跨回合授权、拒绝过期补丁、工具输出过滤和原生中断。工作区合计 80 项通过，服务回退、Relay 断线、鸿蒙合约和 HTTPS MCP 回归通过。

macOS 作业统一在可用的 macos-26-intel 运行器上执行（macos-26 ARM 标签在当前仓库排队无可用运行器，会在 15 分钟后被取消）。Intel 作业另运行 scripts/package-apple-silicon.sh 交叉构建并校验 arm64 应用与 DMG，产物以标准 desktop-aarch64-apple-darwin（含 dist/*.dmg）归档供标签发布收集，但不作为原生 ARM 测试运行证据。

### 结构化提问

`cargo test -p aster-server --test runtime questions::` 启动实际 Server 与受控 ACP / Codex 协议进程，检查类型、回合隔离、双端同时提交、退回、取消、Viewer、更新角色与重启。另核对数据库、WAL、在线快照和事件均无测试回答原文。该组不连接在线模型。

S92 Linux 执行 `PROFILE=debug xvfb-run -a -s '-screen 0 1440x960x24' python3 tests/desktop.py --questions`。当时人工核对了空必填项阻止提交、标签稳定值、选填文字、返回后恢复和 [原生界面](screens/desktop-question-dark.png)。当前脚本显式断言 pending、选择后的提交完成、questions.state=accepted 和 output=answer verified，并保留切换主题的截图；上述人工交互不能都算作自动断言。重复执行补充、上下文、看板与 Agent 管理用例均通过。

iOS 配对夹具使用每轮独立的回环 TLS、测试邀请码和临时主机。XCTest 只拿到请求短时邀请的随机凭据。测试控制器只为本轮指定的模拟设备验证待审批状态、核对并审批指纹，测试结束再撤销。分发包与正式服务没有测试路由。2026-12-30 本地 `python3 tests/mobile_fixture.py check` 通过重用拒绝与撤销，Swift 文件仅解析，模拟器检查另计。

### 跨平台构建排障

Intel 主机的交叉打包脚本把目标目录写到从 Packager.toml 读取的 binariesDir。用 0.11.8 和两份带不同标记的程序生成并解开 DEB，本地重现仅传 --binaries-dir 时仍选择默认程序，改用配置字段后选中预期程序。Mac 作业还应检查 Mach-O 架构以及包内外字节一致性。这项检查独立于原生 ARM 运行。

Linux 问答测试按实际输入框边框定位，避免不同 CJK 字体度量导致漏输。Mac XCTest 之外的 ACP 集成测试预热系统 Python，文件代理测试进程与其他 ACP 对端使用相同的 30 秒限制。未更改正式 Agent 的超时政策。

S94 在 Robolectric API 35 执行手机配对、会话、表单、审批和 PTY 共 7 项，三轮通过。新场景从当前线程打开提问，验证禁止空提交、返回保留草稿和另一客户端在应用后台关闭表单。Android 模拟器和 iOS XCTest 另按真实控件标识测试，结果独立记录。

S95 `node tests/harmony-contract.mjs` 让实际 ArkTS 编码器与临时 Server 通信，网络接口由 Node 替代。覆盖整数、小数、布尔、可选省略、文本、枚举、多选、Viewer 权限和重复回应。OpenHarmony 6.1.0.31 API 23 独立干净构建通过，临时签名证书链、载荷一致性和修改拒绝均通过。没有运行真机测试。

Android API 35 [模拟器任务](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52698967267/job/163093806864) 已在 a77a40d 通过 HTTPS 注册、Agent 提问、选项和补充文字、审批与终端测试。[提问界面](https://github.com/NEO-ASTER-AI/Aster-Android/blob/main/docs/screens/android-agent-question.png) 使用隔离服务器的测试问题。

S96–S97 的覆盖在 `progress/tests.rs`、`apps/server/tests/support/{questions,discovery,codex_app}.rs`。用四个受控协议进程检查计划替换、步骤上限、工具去重和状态、私有字段过滤、等待回答时刷新、重启、分支和旧库跨页迁移。对端使用确定性测试脚本。

S98 在独立 Xvfb 执行 `python3 tests/desktop.py --progress`，按计划条定位详情，检测侧栏出现和关闭，切换深色后选择回答，核对 Server 报告四个步骤、三个工具均完成。662 × 770 紧凑窗口是当时人工截图核对，不是当前脚本的自动断言。

S99 在本地 3 轮各 7 个 Robolectric 用例中使用 HTTPS 临时 Server，待回答时展开进度、后台切换、另一端改标题、返回检查展开状态和草稿，再提交答案核对完成数及末项。模拟器操作另在 tests/android_ui.py。iOS 增加展开、读取进度值和完成回执的原生测试，本地仅验证语法。

S100 的 ArkTS 合约检查等待问题期间当前计划与工具、回答后刷新以及内部字段过滤。OpenHarmony API 23 干净构建核对 QuestionPanel 和 ProgressPanel 的产物，临时证书的签名和改动拒绝均通过。S101 的 [iOS 模拟器回归](https://github.com/NEO-ASTER-AI/Aster/actions/runs/52698403916/job/163091615686)完成手工短码、授权前后、应用重启、文件写入审批、工作流问题、收件箱、用量、暂停恢复和补充。该提交早于 Agent 提问和进度卡。

重启用例强制终止 Server 之后重建 HTTP 客户端，保留原设备令牌，避免把失效连接池中的旧 socket 当作新服务的连接。连续五轮运行 `cargo test -p aster-server --test runtime restart`。生产代码没有增加写入重试。

当前提交重跑完整 Workspace、Release、MCP、HarmonyOS、服务、Relay、更新及包配置命令均通过，45 个 Server 集成测试全部成功。`context_snapshot_survives_queue_restart_and_fork` 另连续五次通过；15:19 的旧失败日志早于修复提交，不再作为当前代码结论。

S102 本地 Android JVM 8 项通过，覆盖首次深链、重复 onNewIntent、无效 HTTPS 主机保留原表单和确认前不发起登记。ArkTS 合约实际执行 EntryAbility 的 onCreate/onNewWant；OpenHarmony 6.1.0.31 干净构建检查生成 module.json 中的 aster/pair 路由、组件及临时签名。Swift 源码和 XCTest 通过语法解析。Android 与 iOS 原生模拟器验证分别见 Aster-Android/smoke.sh 与 Aster-iOS/UITests/RemoteUITests.swift；当时结果待对应提交 CI，不能以 JVM 或语法检查替代，后续状态见 ACCEPTANCE.md 和独立仓库工作流。

### 桌面工作区

S103–S104 的 Server 测试使用两个独立 Git 目录及同一个 Agent，检查工作目录、文件审批、项目记忆、分支、工作流和重启后的读取。`cargo test -p aster-server --test runtime projects` 可复跑服务端用例；`xvfb-run -a -s '-screen 0 1440x960x24' python3 tests/desktop.py --projects` 验证真实窗口的项目选择、新建会话和外部 Git 变更刷新。`CreateInWorktree` / `WorktreeOptions` 尚无专用回归测试，不能由 Git 增删工作树测试推定已覆盖。

S105 的 `--terminal` 用例先在 Server 创建 PTY，再从桌面附加，读出已有内容。切换到「适应窗口」后缩小窗口，读取 Server 上实际的行列数。终端退出后继续读取最终画面，另有访问其他会话终端的拒绝用例。

S106–S107 由 CPUI 测试检查跨主机恢复会话和分屏草稿、命令面板定位、文件图片预览与引用。此次桌面窗口回归覆盖 Linux，并另行生成真实 JPEG 验证同一图片预览管线。

S108 将 Server 装配抽为 `aster-server::Service`，Desktop 与独立 Server 二进制共同调用。`managed_host_persists_pairs_devices_and_stops_on_drop` 使用真实回环服务验证端口复用、邀请领取、设备授权、释放后管理员和设备均不可访问，Unix 凭据权限为 0600。隔离 Xvfb 在不启动外部 Server、未提供任何连接环境变量时运行真实 `aster-desktop`，界面显示「这台电脑」并自动发现本机 Agent；进程结束后回环端口拒绝连接。原显式连接模式另执行 `python3 tests/desktop.py`，只验证启动和截图，不把它算作业务断言。

本轮 97 项 Rust 测试、Workspace 全目标检查、Clippy `-D warnings`、三个包配置测试、Desktop/Server Release 构建及 `git diff --check` 通过。`x86_64-pc-windows-gnu` 的完整 Desktop `cargo check` 也通过。配对回归使用同一协议的回环客户端，不代替 HTTPS/Relay 真机链路；Windows、macOS 安装和原生移动设备仍未实机验收。

S109 工作台迭代后 Desktop 单测增至 30 项，全工作区 103 项 Rust 测试通过。首页发送测试验证先创建、后绑定真实 ID，并发选择不会误发；附件迁移、角色权限、Studio 选中状态和 JPEG 解码均覆盖。Xvfb 实际运行 `--projects`、`--context`、`--terminal`、`--studio`、`--tools`、`--board`、`--agents`、`--steer`、`--questions`、`--progress` 十个场景，默认窗口另做启动截图（无业务断言）。测试按新控件中心与主题边界更新坐标，未删除原有业务断言；中间失败的截图不作为通过证据。当前 Release 截图已纳入 `docs/screens/workbench-home.png` 与 `workbench-session.png`。

首轮记忆选择仍需要已有真实会话；首次消息中的记忆引用、Windows/macOS 实际窗口和不同 DPI 视觉验收留待后续。子代理用于结构审查、主题、独立测试与看图审查；停止了一次过度像素分析的 X11 子任务，最终交互由主线逐场景验证。

文档审计另行修复 Viewer 的 worktree_sessions 能力裁剪、恢复快照的版本提示及 v14 checkout 校验。`viewer_cannot_see_write_or_worktree_session_capabilities` 和 v14 在线备份/隔离恢复通过，当前工作树专用创建协议仍缺专用回归测试，文档已明确保留该缺口。

S110 补齐会话右侧的任务、侧聊与产物面板，工作流编辑器支持节点拖动、缩放和中键平移。侧聊使用独立后台请求，产物新建和编辑沿用 Server 的版本协议；`--shelf` 在真实窗口验证产物 v1 到 v2、独立侧聊完成且主会话历史不变。完整 Workspace 共 195 项 Rust 测试通过，其中 Desktop 79 项通过、1 项忽略；格式、Clippy `-D warnings`、全目标检查和三个包配置测试通过。

本轮 Linux Xvfb 逐一运行 `--projects`、`--context`、`--terminal`、`--studio`、`--tools`、`--board`、`--agents`、`--steer`、`--questions`、`--progress`、`--workbench`、`--plugins`、`--providers`、`--models`、`--access`、`--files`、`--browser`、`--shelf` 十八个场景。浏览器场景以非特权用户运行，覆盖导航、输入、链接、截图草稿与 ACP 附件；不能以 root 启动 Chrome 被保留为安全限制。Release 再跑 `--shelf` 和 `--providers` 通过。

cargo-packager 0.11.8 已生成当前 DEB、AppImage 和 pacman 源码包。DEB 与 tar.gz 内主程序和 Release 字节一致，AppImage 仅增加 `$ORIGIN/../lib` RUNPATH；包内没有第二个 `aster-server`。解包后的 AppImage 程序完成首次模型配置与流式对话，动态库无缺失。第三方在线账户、Windows/macOS 安装和不同 DPI 仍未在本机验收。

S111 使用独立子代理完成调研、编码和审查，主线复跑全部验证。`draft_memory` 覆盖不预建会话、默认目录/具名项目作用域、五角色权限、Operator 只读引用、目标切换清理、过期成功/失败回包隔离、创建与提交失败草稿保留。`--first-memory` 从真实空工作台搜索并选择记忆，确认首轮任务和文本 Agent 输入只含选中项。

`WorktreeOptions` / `CreateInWorktree` 新增三个真实 Server 集成测试，覆盖有效选择、绑定工作根、伪造/过期/跨项目 ID、Viewer、归档/回收恢复及进程重启。`GitChange::Push` 复用审批链，以本地 bare remote 验证批准前零写入、批准后精确 HEAD、HEAD/URL 变化失败、非快进不覆盖、Viewer/危险协议/多 push URL 拒绝、tag/镜像配置不扩张及失败事件凭据脱敏。推送网络超时固定 60 秒，Unix 使用独立进程组回收；等待审批时所有 Git 写申请入口均禁用。`--git-push` 从真实 Git 面板申请并批准，核对远端引用和界面刷新。

当前 Workspace 为 220 项 Rust 测试通过、2 项环境忽略（独立 Office 读取器和普通用户 Chrome 单测）；Desktop 为 93 项通过、1 项忽略，Server 集成 66 项通过。`cargo fmt --all --check`、全目标 `cargo check`、Clippy `-D warnings`、`git diff --check`、三个包配置测试和 `tests/mcp_http.py` 通过。`tests/remote_desktop.py` 再次通过认证、策略、图像和键鼠检查。

Linux Xvfb 在 S110 十八场景基础上新增 `--first-memory`、`--git-push`，二十个场景全部由当前源码复跑通过；浏览器继续使用非 root 临时副本。设备 fake 命令测试以互斥锁消除了可复现的 ETXTBSY 并行竞态，相关模块连续 100 次、Desktop 连续 10 次由子代理验证。CI 已加入两个新窗口场景。S111 未连接真实 GitHub/GitLab 或其他托管远端，未重新生成 Release 安装包；Windows/macOS、不同 DPI 和真实在线账户仍需独立验收。

S112 新增总览停止/归档、Prompt Stash 和侧聊交互。`Card.current_task` 用任务 ID 绑定停止确认，`active_workflows` 阻止仍有活动/暂停工作流的归档；归档恢复继续使用现有归档页。暂存箱覆盖完整文本/附件/记忆/模型、恢复/交换、清空撤销、新会话目标与迁移、host/pane/session 隔离、权限清除及迟到回执保护。`/side`、`/btw` 验证主会话不 Submit/Steer、失败草稿保留和独立子会话；已有侧聊以 `SubmitWithOptions` 选择模型与推理强度；S112 当时未提供 Agent 重绑定，S117 已补空闲侧聊 Agent 切换与一键切回。

当前 Workspace 为 271 项 Rust 测试通过、2 项环境忽略；Desktop 为 141 项通过、1 项忽略，Server 集成保持 66 项通过。新增 `--overview-actions`、`--stash`、`--side-command` 并全部纳入 Linux CI。加上 S110/S111 场景，当前共 23 个 Linux Desktop 窗口场景由当前源码复跑通过。模型和项目授权场景修正了新增 Composer 按钮导致的坐标漂移，保留 fixture-large/high、真实提交及 Rewind/Redo 不断言删减。浏览器首轮出现一次附件等待超时，随后两次独立非 root 复跑通过，未改业务断言。

格式、Clippy `-D warnings`、全目标检查、包配置和 `git diff --check` 通过；Windows GNU 全工作区交叉检查通过。既有 Windows PDF 条件代码仍有警告，本轮未做无关重构。S112 未实现跨主机总览、批量操作、侧聊多浮窗/拖拽，也未重新生成 Release 安装包。

S113 收件箱使用 `Notice.waiting/reference` 精确投影当前待办。两栏与窄屏切换不切换主会话；Agent 结构化问题复用共享表单，工作流按 run/node 回答，审批同时检查任务与 approvals 表，Reviewer 及以上才可 Decide。独立 seq+epoch 请求通道不进入 Studio；草稿、自动下一项、写失败提示保留、阅读状态逐项撤销、无关 Ok/Error 隔离、动作通道满/关闭回滚均有回归。`Task.decision` 为兼容性的可选字段，避免重复处理其他设备已决定的审批。

同一工作流只对最新 `WorkflowQuestion` 标记 waiting，旧事件按阅读状态归组；写失败提示在自动 reload 后保留，可关闭或重试。`--inbox-actions` 在真实窗口覆盖 Waiting/New/Seen、保持主会话和草稿、敏感输入拒绝后再回答、Agent/工作流/文件审批、阅读下一项与撤销、失败和暂停目标、窄屏列表/详情返回。`--board` 同步保留置顶、单条已读、工作流回答、历史批注和紧凑布局。

当前 Workspace 为 313 项 Rust 测试通过、2 项环境忽略；Desktop 为 177 项通过、1 项忽略，Server 集成为 69 项通过。加上 `--inbox-actions`，当前共 24 个 Linux Desktop 窗口场景全部通过，且新场景已加入 CI。独立最终审查无 P0/P1；自动标记已读的发送失败也纳入回滚，Agent 等待投影要求任务仍运行。

格式、Clippy `-D warnings`、全目标检查、包配置、Python/CI YAML 和 `git diff --check` 通过。S113 未实现持久化 Later、跨主机聚合或领域操作撤销，未重新生成 Release 安装包。

S114 以 SQLite v21 实现按设备持久化 Later。`notice_snoozes` 与已读覆盖分离，主 Inbox 在 100 条窗口前过滤未到期项；LaterList 独立按到期排序。存储覆盖迁移、per-actor、重启、撤销/改期、时间边界、到期恢复、MarkRead/SetNotice 保留 snooze、窗口与级联。Desktop 覆盖 1 小时/1 天/1 周、取消、独立 undo、派发回滚、Later 直接回答、自然到期清理 Later undo、LaterList 失败保留上一份快照及恢复收敛。

`--inbox-later` 在真实窗口验证 `Status.later/now`、稍后列表、活跃未读计数、改期/取消、阅读与 Later 双撤销、等待提示，以及通过测试 SQL 将 until 改为过去后由现有 Events 心跳恢复。自然到期后旧撤销横幅消失。`--inbox-actions` 已按新布局重校准，后续 `--board` 也通过。`--inbox-later` 已纳入 CI，当前共 25 个 Linux Desktop 窗口场景通过，浏览器继续以非 root 隔离运行。

移动端同步验证：Android Robolectric 20 项，覆盖 bare remote 审批推送、防重、Viewer、项目权限、现代空 projects/旧协议、waiting 和 decision；HarmonyOS 合约与 HAP 构建通过，覆盖多 Agent、configured 缺覆盖和失效项目；iOS fixture、源码与包配置检查通过，覆盖 configured/managed/缺覆盖/多 Agent/waiting/decision。当前没有可用 Android/iOS 模拟器或实体设备，以上不代替 Mac/Xcode、设备 ArkUI、后台恢复、TLS 或推送验收。

当前 Workspace 为 349 项 Rust 测试通过、2 项环境忽略；Desktop 为 203 项通过、1 项忽略，Server 集成为 70 项通过。格式、Clippy `-D warnings`、全目标检查、包配置、Python/CI YAML 和 `git diff --check` 通过。S114 未重新生成 Release 安装包；Later 的自定义日历时间、跨主机聚合和设备级 UI 验证仍待后续。

S115 新增统一 Harness 注册表与目录。版本探测只针对 discovery.agents 白名单，其他目录项只做文件检查；PATH 扩展、旧默认配置一次性原子迁移、Viewer 路径脱敏、同名手工 Agent 不误标、重扫失败保留待重试状态和 spawn_blocking 均有回归。Pi 以 `-p --no-session --no-tools` 基础文本接入，禁止工具副作用；完整 JSON/RPC、安装/更新和真实在线供应商验证未纳入。

`--harness` 验证已安装/未安装、Pi 1.12.0 与基础文本提示、搜索/空态、安装方式弹窗、重扫添加/移除、1240×820 浅色和 560×700 深色；`--agents` 保留暂停、并发、停止重启和审批，`--providers` 验证内嵌主机兼容。当前 Workspace 为 370 项 Rust 测试通过、2 项环境忽略；Desktop 为 211 项通过、1 项忽略，Server 集成为 71 项通过。`--harness` 已加入 CI，当前共 26 个 Linux Desktop 窗口场景通过。

S116 本机 Provider 编辑覆盖已有配置预填、名称/类型不可修改、密钥保留/替换/显式清除且不回显、keyed Chat 地址变更禁止沿用旧密钥、Chat 无密钥可用、锁内原子替换与失败回滚、无临时文件或 .retired、重启后 TurnChoices、原会话历史不变和移除后同名仍不可重建。DesktopAgents::replace 仅替换手动且非 immutable/discovered 的 Agent，不改 agent_roots。Desktop 保存后刷新 Status/TurnChoices，并清理主面板及 companions 的模型/额度缓存与 chosen 覆盖；CPUI 覆盖只读字段、密钥提示、权限、错误保留与缓存清理。`tests/desktop.py --providers` 追加真实窗口编辑、错误保留、密钥清除、模型/地址刷新与历史保留场景，并已加入 Linux CI。当前 Windows 执行 Desktop 213 项通过、1 项忽略，Server 5 项通过；`cargo test --workspace --locked --no-fail-fast` 仅既有 aster-execution worktrees 单测失败，另有既有 4 条 PDF 条件编译警告，未做无关修改。Linux 已复跑扩展后的 `--providers`，首次配置、显式模型列表、流式对话、地址变更拒绝、清除密钥、模型刷新和历史保留均通过；Windows/macOS 真实窗口另验。


S117 实现空闲侧聊 Agent 切换与重绑定（SQLite v22）。存储覆盖 origin/parent/归档/删除、活动任务各态、审批与 workflow、CAS/并发、触发器失败回滚、全量 `native_sessions` 清理、任务级 Agent 归属与 usage、项目允许列表与无项目默认 cwd、重启持久化及 v21→v22 迁移。Execution/Server 覆盖有效权限不扩大矩阵（含 `agent_commands`/`agent_patches`、项目覆盖与缺失 base 语义）、worktree 预检与 `validate_turn_options` 期望 Agent 事务校验；Desktop 覆盖禁用原因、独立 Reply、草稿/模型失败保留与成功清理、companion 刷新、紧凑布局与键盘选择。`--side-rebind` 已加入 Linux CI 工作流场景列表。Windows 实际运行：aster-protocol 14、aster-storage 44、aster-desktop 220 通过/1 忽略、aster-execution 侧聊 4 项通过（全量 execution 7 通过/1 项既有 worktrees Windows 基线失败；打开终端 PTY 用例为 `#[cfg(unix)]`，仅在 Unix 编译运行，Windows 验证边界见单测注释）。Server 集成测试为 Unix 用例，当前 Windows 未运行；Linux `tests/desktop.py --side-rebind` 最终版本连续三次通过，覆盖草稿/历史保留、默认模型切换、一键切回、运行中拒绝和紧凑布局；Windows 真实窗口另验。

S118 桌面项目、侧栏、总览与文件面板。Linux 下先构建 Desktop 与 Server，再运行 `xvfb-run -a -s '-screen 0 1440x960x24' python3 tests/desktop.py --board --direct-answer`。该场景打开总览的待处理页，直接回答工作流问题，核对服务端输出和看板计数。原 `--board` 继续覆盖收件箱路径。CPUI 测试另覆盖总览回答 Agent、缺失引用及权限限制、右键目标与归档状态复核、打开已有目录时保留输入、表格和 Markdown 原文编辑及行定位。项目目录查询需主机开启登记且调用者为管理员。Linux PDF 测试依赖本机渲染及沙箱工具，未验证 Windows 与 macOS。本轮已实际运行 `--board --direct-answer`，工作流回答、服务端输出和看板待处理清零均通过。

S119 当前筛选批量归档。Desktop 测试覆盖项目/状态/Agent/文本组合筛选、全部跨页目标、非空闲排除、冻结标题、确认期间陈旧整批中止、Viewer/离线和准确调用；25/26 项目标在容量 16 的测试通道中仍只生成一个 `ArchiveBatch`，验证不受生产 24 容量限制。后台逐项调用既有 Archive，全部成功报告实际数量，部分失败报告成功/失败数及失败标题。Linux 实际运行 `xvfb-run -a -s '-screen 0 1440x960x24' python3 tests/desktop.py --overview-actions --batch-archive`，单项停止/归档、恢复及批量归档两个会话通过；该扩展已加入 CI。最终 `cargo fmt --all --check`、全工作区 Clippy `-D warnings`、`git diff --check` 通过，Rust 共 417 项通过、2 项环境忽略。

S120 使用提取的 Kettu 0.2.1 在独立 Xvfb、临时 HOME/XDG 和代理隔离下做真实鼠标键盘对照，未登录或发送真实 Agent 任务。确认输入显示“草稿”、离开后直接返回、Alt+Shift+S 清空并计数、恢复后草稿标记重现。Aster 对应实现复用 `stash_current_prompt`，CPUI 覆盖文本、记忆上下文、无草稿对话框、已有会话、空输入、Viewer，以及首条 Create 等待期草稿/记忆和暂存计数保持不变。Linux 实际运行 `--stash --draft-shortcut` 通过标记、返回、快捷键暂存和恢复，原 `--stash` 完整回归通过。最终全工作区 Rust 共 422 项通过、2 项环境忽略，格式、Clippy `-D warnings` 和 `git diff --check` 通过。REA Computer Use 的请求路由因缺少运行时归档不可用，Electron 主动捕获被目标 inspector fuse 拒绝；本轮证据来自真实 X11 操作，不声称使用了 REA 容器。

S121 设置搜索与键盘/首页交互。CPUI 覆盖设置过滤、组名、无结果清除、Ctrl+F 焦点、Ctrl+O 权限、无项目目标、Create 等待期保护、侧栏可见顺序、分屏焦点路由，以及宽屏居中、dense、560×480 和窄双分屏控件边界。真实 X11 分别复跑 `--workbench --keyboard-parity`、`--first-memory`、原 `--stash`、`--stash --draft-shortcut`、`--providers`、`--workbench` 和 `--models`，全部通过；键盘 parity 覆盖无项目创建、项目对话框、前后会话、首页居中及设置过滤/空态。首页变化后的测试按无引用、带引用和通知关闭状态修正坐标，未回退生产布局；项目自动标题场景先全选再命名。最终全工作区 Rust 共 434 项通过、2 项环境忽略，格式、全工作区 Clippy `-D warnings` 和 `git diff --check` 通过。独立复审结论为 Merge OK。
