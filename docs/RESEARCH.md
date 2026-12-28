# Kettu 调研 · 2026-12-28

本机 Git 检出 b72a0ba6428f646149afeeb6341175d8a4e7a7e1（提交日 12-27）与 GitHub API 缓存 v0.1.112 的标签一致，发布于 12-28 02:33:27 UTC。package.json 的 0.0.0 是占位。发布说明涵盖 Inbox、远程桌面、主机提及、Kimi 目标、切换性能。初次 DNS 失败，后续用 GitHub releases/latest 在线核对了标签、日期和目标 SHA。[源码](https://github.com/KettuAI/Kettu/tree/b72a0ba6428f646149afeeb6341175d8a4e7a7e1) · [版本](https://github.com/KettuAI/Kettu/releases/tag/v0.1.112)

## 代码和运行路径

统计 src 中 ts/tsx，括号为文件名含 .test. 的数量。renderer 3276 (221)，preload 13 (2)，main 532 (208)，agent-host 2316 (840)，remote-host 123 (60)，terminal-host 38 (15)，device-host 34 (11)，plugin-host 9 (1)，daemon 101 (44)，shared 1251 (479)。已做全树索引及主链路抽查，未逐行审阅或执行上游测试。

- electron.vite.config.ts 和 vite.{daemon,web,viewers}.config.mts 拆分目标。main/agent-host.ts、daemon/forked-host.ts 接入宿主，shared/agent-host.ts 定义参数、结果和事件。agent-host/rpc.ts 按 portId 和设备上下文校验、限流、分发和降级 diff。断开释放观察关系。shared/remote/allow-list.ts 限制设备方法。
- agent-host/catalog.ts → agent-manager/slot.ts → driver.ts。单进程 stdio 和 hosted 驱动生命周期不同。agents、providers、账户、环境和启动选项分别维护。acp/connection.ts 处理流式 session/update、工具、审批及厂商差异，另有 codex、claude、pi 专用路径。agent-process.test.ts 对 EBUSY/ETXTBSY 有界重试，与 ENOENT 区分。
- sessions.ts 持有活动会话，shared/thread.ts 表达消息，session.patches 推增量，sessions.list(since) 按 revision 返回 changed/removed 或 full。session-dispatcher.test.ts 覆盖过期摘要、发送失败释放订阅和远端权限传递。storage.ts 对带版本 JSON 做迁移、合并写入和原子替换，search/index.ts 独立维护 SQLite 索引。
- terminal-host/terminals.ts 管理 node-pty，flow.ts 处理流控，replay.ts 保留有界 UTF-8 尾部。agent-host/workflow/engine.ts 沿图边推进，核对角色和交付项。routines/scheduler.ts 按墙钟重算定时器，考虑配额暂停。
- remote-host/relay-switch.ts 按开关建立出站连接。remote-host/pairing.ts 仅允许一次在途配对，五分钟有效、五次失败失效，确认绑定 attempt。shared/remote/noise.ts 以 Noise IKpsk1 配对，IK 重连。protocol.ts 握手后协商能力，按 received 恢复。生产 Relay 服务端实现待另核。
- docs/plugins.md、packages/plugin-api 和 agent-host/plugin-runtime 区分声明式扩展、QuickJS WASM 权限沙箱、显式本机程序。安装校验路径、符号链接、大小、数量和大小写冲突。docs/themes.md 的 DOM 选择器需转换为 CPUI 主题语义。

## 回归线索

缓存有 159 个 Release、13422 个 issues API 条目（含 PR）、最近 100 条 PR。大 PR 文件尾部截断，仅解析出前 3782 条完整记录。抽样报告未复现。长文件名附件、跨 Markdown 样式查找、远端子会话权限继承应分别测试。[#13502](https://github.com/KettuAI/Kettu/issues/13502) · [#13499](https://github.com/KettuAI/Kettu/issues/13499) · [#13479](https://github.com/KettuAI/Kettu/issues/13479)

会话切换及隐藏 DOM 回收、Kimi 目标和版本提升有 PR 记录。ROADMAP.md 把 NAT 穿透、Android 原生端列为后续，Issue 标题不足以确认交付。HarmonyOS 来源为 Aster 任务书。[#13126](https://github.com/KettuAI/Kettu/pull/13126) · [#13134](https://github.com/KettuAI/Kettu/pull/13134) · [#13197](https://github.com/KettuAI/Kettu/pull/13197) · [路线图](https://github.com/KettuAI/Kettu/blob/v0.1.112/ROADMAP.md)

## 许可

LICENSE 和 package.json 为 AGPL-3.0-only。LICENSE-EXCEPTION 仅授权特定 affectUI 组合，相关文件受单独限制。插件 API 声明按指南另用 MIT。Aster 独立实现，矩阵仅索引公开接口名和位置。若引入 AGPL 覆盖代码，分发时需保留许可及版权、按相应条款提供对应源码，修改版经网络提供交互时还须评估第 13 条源码获取入口。品牌、图标和 affectUI 资产排除在复用范围外。
