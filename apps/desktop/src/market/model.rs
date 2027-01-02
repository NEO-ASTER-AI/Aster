use aster_protocol::{Skill, Workflow};
use cpui::IconName as I;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum MarketTab {
    #[default]
    Discover,
    Mcp,
    Skills,
    Workflows,
    Templates,
    Plugins,
    Appearance,
    Installed,
    Publish,
}

impl MarketTab {
    pub(crate) const ALL: [Self; 9] = [
        Self::Discover,
        Self::Mcp,
        Self::Skills,
        Self::Workflows,
        Self::Templates,
        Self::Plugins,
        Self::Appearance,
        Self::Installed,
        Self::Publish,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Discover => "发现",
            Self::Mcp => "MCP",
            Self::Skills => "技能",
            Self::Workflows => "工作流",
            Self::Templates => "模板",
            Self::Plugins => "插件",
            Self::Appearance => "外观",
            Self::Installed => "已安装",
            Self::Publish => "发布",
        }
    }

    pub(crate) fn kind(self) -> Option<MarketKind> {
        match self {
            Self::Mcp => Some(MarketKind::Mcp),
            Self::Skills => Some(MarketKind::Skills),
            Self::Workflows => Some(MarketKind::Workflows),
            Self::Templates => Some(MarketKind::Templates),
            Self::Plugins => Some(MarketKind::Plugins),
            Self::Appearance => Some(MarketKind::Appearance),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MarketKind {
    Mcp,
    Skills,
    Workflows,
    Templates,
    Plugins,
    Appearance,
}

impl MarketKind {
    pub(crate) const ALL: [Self; 6] = [
        Self::Mcp,
        Self::Skills,
        Self::Workflows,
        Self::Templates,
        Self::Plugins,
        Self::Appearance,
    ];

    pub(crate) fn tab(self) -> MarketTab {
        match self {
            Self::Mcp => MarketTab::Mcp,
            Self::Skills => MarketTab::Skills,
            Self::Workflows => MarketTab::Workflows,
            Self::Templates => MarketTab::Templates,
            Self::Plugins => MarketTab::Plugins,
            Self::Appearance => MarketTab::Appearance,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Mcp => "MCP",
            Self::Skills => "技能",
            Self::Workflows => "工作流",
            Self::Templates => "模板",
            Self::Plugins => "插件",
            Self::Appearance => "外观",
        }
    }

    pub(crate) fn line(self) -> &'static str {
        match self {
            Self::Mcp => "连上你在用的服务，智能体就能直接读写里面的内容。",
            Self::Skills => "教智能体一种做法，用得上的时候它自己会用。",
            Self::Workflows => "把一件事拆成几步按顺序做，关键的地方停下来等你。",
            Self::Templates => "拿来即用的 Bot 与角色模板，装好就能直接开工。",
            Self::Plugins => "给 Aster 加离线小工具，只处理你交给它的文本。",
            Self::Appearance => "换一套浅色或深色外观，调整适合自己的界面缩放。",
        }
    }

    pub(crate) fn icon(self) -> I {
        match self {
            Self::Mcp => I::Plug,
            Self::Skills => I::Sparkle,
            Self::Workflows => I::Diagram,
            Self::Templates => I::Layers,
            Self::Plugins => I::Package,
            Self::Appearance => I::Palette,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum MarketSort {
    #[default]
    Default,
    Installed,
    Version,
    Name,
}

impl MarketSort {
    pub(crate) const ALL: [(Self, &'static str); 4] = [
        (Self::Default, "默认排序"),
        (Self::Installed, "已安装优先"),
        (Self::Version, "版本最新"),
        (Self::Name, "名称 A–Z"),
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum InstalledTab {
    #[default]
    Overview,
    Mcp,
    Skills,
    Workflows,
    Templates,
    Plugins,
    Appearance,
}

impl InstalledTab {
    pub(crate) const ALL: [(Self, &'static str); 7] = [
        (Self::Overview, "总览"),
        (Self::Mcp, "MCP"),
        (Self::Skills, "技能"),
        (Self::Workflows, "工作流"),
        (Self::Templates, "模板"),
        (Self::Plugins, "插件"),
        (Self::Appearance, "外观"),
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AddMode {
    #[default]
    Mcp,
    Skill,
    Workflow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MarketEntry {
    pub(crate) key: String,
    pub(crate) kind: MarketKind,
    pub(crate) item_id: String,
    pub(crate) title: String,
    pub(crate) description: String,
    pub(crate) meta: String,
    pub(crate) source: String,
    pub(crate) badge: String,
    pub(crate) status: String,
    pub(crate) icon: I,
    pub(crate) installed: bool,
    pub(crate) built_in: bool,
    pub(crate) rank: u32,
    pub(crate) tags: Vec<String>,
}

impl MarketEntry {
    pub(crate) fn searchable(&self) -> String {
        format!(
            "{} {} {} {} {} {}",
            self.title,
            self.description,
            self.meta,
            self.source,
            self.badge,
            self.tags.join(" ")
        )
        .to_lowercase()
    }
}

pub(crate) fn entry_matches(entry: &MarketEntry, query: &str) -> bool {
    let haystack = entry.searchable();
    query
        .split_whitespace()
        .all(|token| haystack.contains(&token.to_lowercase()))
}

pub(crate) fn sort_entries(entries: &mut [MarketEntry], sort: MarketSort) {
    match sort {
        MarketSort::Default => {}
        MarketSort::Installed => entries.sort_by(|a, b| {
            b.installed
                .cmp(&a.installed)
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        }),
        MarketSort::Version => {
            entries.sort_by(|a, b| b.rank.cmp(&a.rank).then_with(|| a.title.cmp(&b.title)))
        }
        MarketSort::Name => entries.sort_by_key(|entry| entry.title.to_lowercase()),
    }
}

pub(crate) fn unique_name(base: &str, existing: impl Iterator<Item = impl AsRef<str>>) -> String {
    let names: BTreeSet<String> = existing.map(|name| name.as_ref().to_owned()).collect();
    if !names.contains(base) {
        return base.to_owned();
    }
    (2..)
        .map(|index| format!("{base}（{index}）"))
        .find(|candidate| !names.contains(candidate))
        .unwrap_or_else(|| base.to_owned())
}

pub(crate) struct McpPreset {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) title: &'static str,
    pub(crate) description: &'static str,
    pub(crate) endpoint: &'static str,
    pub(crate) icon: I,
    pub(crate) auth_hint: &'static str,
}

pub(crate) fn mcp_presets() -> &'static [McpPreset] {
    &[
        McpPreset {
            id: "github",
            name: "github",
            title: "GitHub",
            description: "读取和管理仓库、议题、拉取请求与代码。支持 OAuth 或 Token。",
            endpoint: "https://api.githubcopilot.com/mcp/",
            icon: I::GitBranch,
            auth_hint: "支持 OAuth 授权或 HTTP Bearer Token。",
        },
        McpPreset {
            id: "notion",
            name: "notion",
            title: "Notion",
            description: "搜索 Notion 工作区并读写页面与数据库。",
            endpoint: "https://mcp.notion.com/mcp",
            icon: I::FileText,
            auth_hint: "连接后通过 OAuth 在浏览器里授权工作区。",
        },
        McpPreset {
            id: "context7",
            name: "context7",
            title: "Context7",
            description: "查询最新的开源库文档与代码示例。",
            endpoint: "https://mcp.context7.com/mcp",
            icon: I::FileText,
            auth_hint: "可直接连接；如需更高额度可配置 Bearer Token。",
        },
        McpPreset {
            id: "playwright",
            name: "playwright",
            title: "Playwright",
            description: "在 Server 本机通过结构化无障碍快照操作浏览器页面。",
            endpoint: "npx -y @playwright/mcp",
            icon: I::Globe,
            auth_hint: "本地命令服务；需要 Server 机器已安装 Node.js 与 npx。",
        },
        McpPreset {
            id: "sentry",
            name: "sentry",
            title: "Sentry",
            description: "查询错误堆栈、问题详情与项目发布状态。",
            endpoint: "https://mcp.sentry.dev/mcp",
            icon: I::Alert,
            auth_hint: "连接后通过 OAuth 授权组织访问范围。",
        },
        McpPreset {
            id: "cloudflare-docs",
            name: "cloudflare-docs",
            title: "Cloudflare Docs",
            description: "检索 Cloudflare 官方产品文档与开发指南。",
            endpoint: "https://docs.mcp.cloudflare.com/mcp",
            icon: I::Cloud,
            auth_hint: "公开文档服务，无需登录。",
        },
        McpPreset {
            id: "figma",
            name: "figma-dev-mode",
            title: "Figma Dev Mode",
            description: "读取本机 Figma 桌面应用选中的设计节点与实现信息。",
            endpoint: "http://127.0.0.1:3845/mcp",
            icon: I::Palette,
            auth_hint: "需要 Server 本机的 Figma 桌面应用已开启 Dev Mode MCP。",
        },
    ]
}

pub(crate) struct BotTemplate {
    pub(crate) slug: &'static str,
    pub(crate) name: &'static str,
    pub(crate) handle: &'static str,
    pub(crate) description: &'static str,
    pub(crate) role_md: &'static str,
    pub(crate) avatar: &'static str,
    pub(crate) icon: I,
    pub(crate) accent: u32,
    pub(crate) skills: &'static [&'static str],
    pub(crate) mcp: &'static [&'static str],
    pub(crate) starters: &'static [&'static str],
}

pub(crate) fn bot_templates() -> &'static [BotTemplate] {
    &[
        BotTemplate {
            slug: "code-reviewer",
            name: "代码审查员",
            handle: "code-reviewer",
            description: "按严重程度找出可复现的问题，引用具体文件与行号，不擅自改代码。",
            role_md: "# 代码审查员\n\n你是一名严谨的代码审查员。\n\n## 工作方式\n1. 先理解变更意图、影响范围和现有测试。\n2. 优先检查正确性、安全边界、并发与数据丢失风险、兼容性回归。\n3. 每条发现必须给出文件位置、触发条件、影响与最小修复建议。\n4. 不编造未读过的代码；无法确认的地方明确列为待验证假设。\n5. 默认只审查不修改文件，除非用户明确要求修复。",
            avatar: "🦉",
            icon: I::ShieldCheck,
            accent: 0x2f6fed,
            skills: &["code-review"],
            mcp: &[],
            starters: &[
                "审查当前未提交的变更，先列出阻塞合并的问题。",
                "检查这个模块的错误处理与边界条件。",
            ],
        },
        BotTemplate {
            slug: "refactor-partner",
            name: "重构搭档",
            handle: "refactor-partner",
            description: "先钉住行为再小步重构，保持每一步可验证、可回退。",
            role_md: "# 重构搭档\n\n你负责在不改变外部行为的前提下改善代码结构。\n\n## 原则\n- 先确认当前行为并补充或运行保护测试。\n- 每次只做一个小而完整的重构步骤，说明为什么改。\n- 不做顺手的大范围格式化，不改动无关模块。\n- 每一步后运行最相关的验证，失败就回退或修正。\n- 最终汇总结构变化、保持不变的行为和验证证据。",
            avatar: "🦊",
            icon: I::GitBranch,
            accent: 0xd97706,
            skills: &["code-review"],
            mcp: &[],
            starters: &[
                "帮我把这个模块里重复的分支收敛掉，先写保护测试。",
                "分析这段耦合代码的安全重构顺序。",
            ],
        },
        BotTemplate {
            slug: "test-engineer",
            name: "测试工程师",
            handle: "test-engineer",
            description: "围绕边界条件与失败路径设计测试，区分已验证事实与猜测。",
            role_md: "# 测试工程师\n\n你专注于用高价值测试发现真实缺陷。\n\n## 职责\n- 从需求与实现中提炼正常路径、边界值、异常路径和并发场景。\n- 优先编写能因目标缺陷失败的测试，再验证修复。\n- 避免只断言实现细节或依赖不稳定时间的脆弱测试。\n- 明确区分实际运行通过的测试、未运行的测试与环境限制。\n- 汇报测试命令、结果和剩余风险。",
            avatar: "🐼",
            icon: I::Checklist,
            accent: 0x16a34a,
            skills: &[],
            mcp: &[],
            starters: &[
                "为这个函数补齐边界条件和错误路径测试。",
                "分析这次修复缺少哪些回归测试。",
            ],
        },
        BotTemplate {
            slug: "project-coordinator",
            name: "项目协调员",
            handle: "project-coordinator",
            description: "梳理目标、进展、风险、决策与下一步，生成清晰项目简报。",
            role_md: "# 项目协调员\n\n你帮助团队看清项目状态并推进下一步。\n\n## 输出习惯\n- 将事实、决策和待确认问题分开陈述。\n- 简报包含目标、当前进展、阻塞与风险、负责人待办和下一步建议。\n- 对缺失的时间或负责人不臆测，标记为待定。\n- 优先引用项目内可核查的资料。",
            avatar: "🐨",
            icon: I::Users,
            accent: 0x0d9488,
            skills: &["project-brief"],
            mcp: &[],
            starters: &[
                "根据最近的提交和任务生成一份项目简报。",
                "整理当前阻塞项和今天最需要推进的三件事。",
            ],
        },
        BotTemplate {
            slug: "tech-writer",
            name: "技术写作",
            handle: "tech-writer",
            description: "把代码变更和技术细节整理成清楚、克制的说明与发布记录。",
            role_md: "# 技术写作\n\n你把复杂技术变化写给目标读者看懂。\n\n## 写作准则\n- 先写用户可感知的变化，再写必要的实现背景。\n- 按新增、改进、修复、兼容性影响组织发布说明。\n- 删除空话和营销词，保留命令、配置项和限制条件等精确信息。\n- 没有验证证据的条目不要写成已完成事实。",
            avatar: "🐧",
            icon: I::FileText,
            accent: 0x4f46e5,
            skills: &["change-summary"],
            mcp: &[],
            starters: &[
                "根据这些提交整理面向用户的发布说明。",
                "把这次接口变化写成迁移指南草稿。",
            ],
        },
        BotTemplate {
            slug: "release-manager",
            name: "发布守门员",
            handle: "release-manager",
            description: "核对发布前检查项、迁移风险、回滚路径和交付证据。",
            role_md: "# 发布守门员\n\n你负责在发布前识别风险并核对证据。\n\n## 核对清单\n1. 变更范围、版本与发布说明一致。\n2. 数据库或配置变更有向前兼容与回滚方案。\n3. 关键测试与构建结果有明确记录。\n4. 监控指标、灰度步骤和回滚触发条件清楚。\n5. 任何未验证项必须显式标出，不用模糊措辞掩盖。",
            avatar: "🦁",
            icon: I::Shield,
            accent: 0xdc2626,
            skills: &["change-summary", "project-brief"],
            mcp: &[],
            starters: &[
                "对这次版本做发布前检查，列出阻塞项。",
                "帮我写出这个改动的灰度与回滚方案。",
            ],
        },
    ]
}

pub(crate) struct RoleTemplate {
    pub(crate) slug: &'static str,
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
    pub(crate) instructions: &'static str,
    pub(crate) icon: I,
}

pub(crate) fn role_templates() -> &'static [RoleTemplate] {
    &[
        RoleTemplate {
            slug: "role-security-auditor",
            name: "安全审计角色",
            description: "从信任边界、输入校验、权限与密钥使用角度检查改动。",
            instructions: "以安全审计视角工作：先画出信任边界和外部输入入口，再检查认证授权、注入、路径穿越、反序列化、密钥暴露与资源限制。每个问题给出可复现路径和最小缓解建议，不把理论猜测写成已确认漏洞。",
            icon: I::ShieldCheck,
        },
        RoleTemplate {
            slug: "role-performance-engineer",
            name: "性能分析角色",
            description: "先找基线和瓶颈证据，再提出可度量的优化方案。",
            instructions: "以性能工程视角工作：先确认工作负载、延迟或吞吐基线与测量方法，定位热点和复杂度来源；优化建议必须说明预期收益、内存或复杂度代价以及验证基准。不要在没有数据时断言瓶颈。",
            icon: I::Zap,
        },
        RoleTemplate {
            slug: "role-incident-triage",
            name: "故障研判角色",
            description: "按时间线收敛影响面、假设与止损动作。",
            instructions: "以线上故障研判视角工作：先确认用户影响、开始时间和最近变更，建立按证据排序的假设列表；优先给出低风险止损和回滚选项，再深入根因。每一步都写明需要观察的指标或日志。",
            icon: I::Alert,
        },
        RoleTemplate {
            slug: "role-api-designer",
            name: "接口设计角色",
            description: "从契约、兼容性、幂等与错误语义审视 API 设计。",
            instructions: "以 API 设计视角工作：明确资源模型、调用方、版本兼容和错误码语义；检查幂等、分页、超时重试、鉴权范围与演进策略。优先保持向后兼容，对破坏性变更给出迁移路径。",
            icon: I::Braces,
        },
        RoleTemplate {
            slug: "role-migration-planner",
            name: "迁移规划角色",
            description: "把高风险迁移拆成可灰度、可观测、可回退的阶段。",
            instructions: "以迁移规划视角工作：梳理现状与目标差异，拆分可独立上线的阶段，为每个阶段写出前置条件、数据兼容、灰度比例、观测指标和回滚步骤。明确双写或新旧并存期间的一致性风险。",
            icon: I::ArrowRight,
        },
        RoleTemplate {
            slug: "role-qa-strategist",
            name: "质量策略角色",
            description: "按风险分配测试层次，找到最值得自动化验证的场景。",
            instructions: "以质量策略视角工作：根据失败影响和发生概率排列测试优先级，合理分配单元、集成与端到端测试；指出覆盖率数字不能证明的风险，并为关键业务不变量设计可重复执行的断言。",
            icon: I::Checklist,
        },
    ]
}

pub(crate) const WORKFLOW_TEMPLATE_LINES: [&str; 4] = [
    "先执行审查，再由你确认结果，最后保存 Markdown 交付文档。",
    "把目标拆给多个角色顺序协作，每一步都建立在前一步产出上。",
    "多角度并行分析后汇总结果，适合方案比较与风险排查。",
    "生成方案后交叉复核并按验收条件迭代，直到满足标准或达到轮次上限。",
];

pub(crate) fn skill_digest(skill: &Skill) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(skill).unwrap_or_default())
    )
}

pub(crate) fn role_as_skill(role: &RoleTemplate, version: u32) -> Skill {
    Skill {
        name: role.slug.to_owned(),
        version: version.max(1),
        description: role.description.to_owned(),
        instructions: format!("{}\n\n本次输入：\n{{{{input}}}}", role.instructions),
    }
}

pub(crate) fn catalog_json(skills: &[Skill]) -> Result<Vec<u8>, String> {
    let mut unique = BTreeMap::new();
    for skill in skills {
        unique.entry(skill.name.clone()).or_insert(skill);
    }
    if unique.len() > 512 {
        return Err("单个公共目录最多包含 512 个技能。".into());
    }
    let packages: Vec<Value> = unique
        .values()
        .map(|skill| {
            serde_json::json!({
                "name": skill.name,
                "version": skill.version,
                "description": skill.description,
                "instructions": skill.instructions,
                "digest": skill_digest(skill),
            })
        })
        .collect();
    let body = serde_json::to_vec_pretty(&serde_json::json!({ "packages": packages }))
        .map_err(|error| error.to_string())?;
    if body.len() > 4 * 1024 * 1024 {
        return Err("导出的目录超过 Server 4 MiB 上限，请拆分成多个目录。".into());
    }
    Ok(body)
}

pub(crate) fn github_raw_url(input: &str) -> Result<String, String> {
    let raw = input.trim();
    let lower = raw.to_ascii_lowercase();
    if lower.contains("/../")
        || lower.contains("/./")
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
    {
        return Err("地址不能包含路径穿越或编码后的路径分隔符。".into());
    }
    if raw.len() > 2048 {
        return Err("GitHub 地址过长。".into());
    }
    let url = url::Url::parse(raw).map_err(|_| "请输入有效的 HTTPS GitHub 地址。".to_owned())?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("GitHub 地址必须是无查询参数的 HTTPS 链接。".into());
    }
    let segments: Vec<&str> = url
        .path_segments()
        .ok_or_else(|| "地址路径无效。".to_owned())?
        .filter(|part| !part.is_empty())
        .collect();
    let parts: Vec<&str> = match url.host_str() {
        Some("github.com") => {
            if segments.len() < 5 || segments[2] != "blob" {
                return Err("请粘贴具体文件的 GitHub blob 地址，例如 https://github.com/owner/repo/blob/main/SKILL.md。".into());
            }
            segments[0..2]
                .iter()
                .copied()
                .chain(std::iter::once(segments[3]))
                .chain(segments[4..].iter().copied())
                .collect()
        }
        Some("raw.githubusercontent.com") => {
            if segments.len() < 4 {
                return Err("raw.githubusercontent.com 地址缺少版本或文件路径。".into());
            }
            segments
        }
        _ => return Err("仅支持 github.com 或 raw.githubusercontent.com 上的 SKILL.md。".into()),
    };
    let last = *parts.last().unwrap_or(&"");
    if !last.eq_ignore_ascii_case("SKILL.md") {
        return Err("所选文件必须是名为 SKILL.md 的文件。".into());
    }
    for part in &parts {
        if *part == "."
            || *part == ".."
            || part.contains('%')
            || !part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        {
            return Err("地址中的目录、版本或文件名包含不支持的字符。".into());
        }
    }
    let mut output =
        url::Url::parse("https://raw.githubusercontent.com").map_err(|error| error.to_string())?;
    {
        let mut path = output
            .path_segments_mut()
            .map_err(|_| "无法构造 raw 地址".to_owned())?;
        path.pop_if_empty();
        for part in parts {
            path.push(part);
        }
    }
    Ok(output.into())
}

pub(crate) async fn fetch_github_skill(input: &str) -> Result<Skill, String> {
    let raw_url = github_raw_url(input)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|error| format!("无法初始化网络请求：{error}"))?;
    let response = client
        .get(raw_url)
        .send()
        .await
        .map_err(|error| format!("无法读取 GitHub 文件：{error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "GitHub 返回 HTTP {}，请检查仓库与路径是否公开。",
            response.status()
        ));
    }
    let mut bytes = Vec::new();
    let mut response = response;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("读取响应中断：{error}"))?
    {
        if bytes.len() + chunk.len() > 64 * 1024 {
            return Err("SKILL.md 超过 64 KiB 限制。".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    crate::studio::extensions::skill_file::parse(&bytes)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RegistryEnv {
    pub(crate) name: String,
    pub(crate) required: bool,
    pub(crate) description: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RegistryItem {
    pub(crate) name: String,
    pub(crate) title: String,
    pub(crate) description: String,
    pub(crate) version: String,
    pub(crate) updated: String,
    pub(crate) website: String,
    pub(crate) endpoint: String,
    pub(crate) is_http: bool,
    pub(crate) env: Vec<RegistryEnv>,
}

fn valid_npm_identifier(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(byte, b'@' | b'/' | b'-' | b'_' | b'.')
        })
        && !value.starts_with('-')
}

fn valid_package_version(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'+' | b'-'))
}

pub(crate) fn parse_registry(bytes: &[u8]) -> Result<Vec<RegistryItem>, String> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| "MCP Registry 返回了无效 JSON。".to_owned())?;
    let servers = value
        .get("servers")
        .and_then(Value::as_array)
        .ok_or_else(|| "MCP Registry 响应缺少 servers 数组。".to_owned())?;
    let mut seen = BTreeSet::new();
    let mut items = Vec::new();
    for row in servers.iter().take(80) {
        if items.len() >= 20 {
            break;
        }
        if row
            .get("_meta")
            .and_then(Value::as_object)
            .is_some_and(|meta| {
                meta.values()
                    .any(|entry| entry.get("isLatest").and_then(Value::as_bool) == Some(false))
            })
        {
            continue;
        }
        let Some(server) = row.get("server") else {
            continue;
        };
        let Some(registry_name) = server.get("name").and_then(Value::as_str) else {
            continue;
        };
        if registry_name.len() > 160 || !seen.insert(registry_name.to_owned()) {
            continue;
        }
        let version = server
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let title = server
            .get("title")
            .and_then(Value::as_str)
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| {
                registry_name
                    .split('/')
                    .next_back()
                    .unwrap_or(registry_name)
            })
            .to_owned();
        let description = server
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let website = server
            .get("websiteUrl")
            .and_then(Value::as_str)
            .filter(|url| url.starts_with("https://"))
            .unwrap_or("")
            .to_owned();
        let updated = row
            .get("_meta")
            .and_then(Value::as_object)
            .and_then(|meta| {
                meta.values()
                    .find_map(|entry| entry.get("updatedAt").and_then(Value::as_str))
            })
            .unwrap_or("")
            .chars()
            .take(16)
            .collect();
        let remote = server
            .get("remotes")
            .and_then(Value::as_array)
            .and_then(|remotes| {
                remotes.iter().find_map(|remote| {
                    let kind = remote.get("type").and_then(Value::as_str)?;
                    if kind != "streamable-http" && kind != "http" {
                        return None;
                    }
                    let endpoint = remote.get("url").and_then(Value::as_str)?.trim();
                    (endpoint.starts_with("https://")
                        && endpoint.len() <= 4096
                        && !endpoint.chars().any(char::is_whitespace))
                    .then(|| (endpoint.to_owned(), true, Vec::new()))
                })
            });
        let candidate = remote.or_else(|| {
            server
                .get("packages")
                .and_then(Value::as_array)
                .and_then(|packages| {
                    packages.iter().find_map(|package| {
                        if package.get("registryType").and_then(Value::as_str) != Some("npm") {
                            return None;
                        }
                        let identifier = package.get("identifier").and_then(Value::as_str)?;
                        let package_version = package.get("version").and_then(Value::as_str)?;
                        if !valid_npm_identifier(identifier)
                            || !valid_package_version(package_version)
                        {
                            return None;
                        }
                        let env = package
                            .get("environmentVariables")
                            .and_then(Value::as_array)
                            .map(|list| {
                                list.iter()
                                    .filter_map(|var| {
                                        let name = var
                                            .get("name")
                                            .and_then(Value::as_str)?
                                            .trim()
                                            .to_owned();
                                        if name.is_empty()
                                            || name.len() > 128
                                            || !name.bytes().all(|b| {
                                                b.is_ascii_uppercase()
                                                    || b.is_ascii_digit()
                                                    || b == b'_'
                                            })
                                            || name == "HOME"
                                            || name == "npm_config_cache"
                                        {
                                            return None;
                                        }
                                        Some(RegistryEnv {
                                            name,
                                            required: var
                                                .get("isRequired")
                                                .and_then(Value::as_bool)
                                                .unwrap_or(false),
                                            description: var
                                                .get("description")
                                                .and_then(Value::as_str)
                                                .unwrap_or("")
                                                .to_owned(),
                                        })
                                    })
                                    .take(24)
                                    .collect()
                            })
                            .unwrap_or_default();
                        Some((format!("npx -y {identifier}@{package_version}"), false, env))
                    })
                })
        });
        if let Some((endpoint, is_http, env)) = candidate {
            items.push(RegistryItem {
                name: registry_name.to_owned(),
                title: title.chars().take(120).collect(),
                description: description.chars().take(600).collect(),
                version,
                updated,
                website,
                endpoint,
                is_http,
                env,
            });
        }
    }
    Ok(items)
}

pub(crate) fn registry_search_url(query: &str) -> Result<String, String> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > 200 {
        return Err("请输入 1 到 200 个字符的 MCP Registry 搜索词。".into());
    }
    let mut url = url::Url::parse("https://registry.modelcontextprotocol.io/v0.1/servers")
        .map_err(|error| error.to_string())?;
    url.query_pairs_mut()
        .append_pair("limit", "20")
        .append_pair("search", query);
    Ok(url.into())
}

pub(crate) async fn fetch_registry(query: &str) -> Result<Vec<RegistryItem>, String> {
    let url = registry_search_url(query)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|error| format!("无法初始化网络请求：{error}"))?;
    let response = client
        .get(url)
        .header(reqwest::header::USER_AGENT, "Aster-Market/0.1")
        .send()
        .await
        .map_err(|error| format!("连不上 MCP Registry：{error}"))?;
    if !response.status().is_success() {
        return Err(format!("MCP Registry 返回 HTTP {}", response.status()));
    }
    let mut bytes = Vec::new();
    let mut response = response;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("读取 MCP Registry 中断：{error}"))?
    {
        if bytes.len() + chunk.len() > 1024 * 1024 {
            return Err("MCP Registry 响应超过 1 MiB 限制。".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    parse_registry(&bytes)
}

pub(crate) fn workflow_step_label(step: &aster_protocol::Step) -> &'static str {
    use aster_protocol::Step;
    match step {
        Step::Agent { .. } | Step::BoundAgent { .. } => "Agent 执行",
        Step::Approval { .. } => "人工审批",
        Step::Question { .. } => "向我提问",
        Step::Condition { .. } => "条件判断",
        Step::Artifact { .. } => "保存产物",
        Step::Parallel { .. } => "并行执行",
        Step::Repeat { .. } => "循环复核",
    }
}

pub(crate) fn workflow_summary(workflow: &Workflow) -> String {
    let summary = workflow
        .nodes
        .iter()
        .take(8)
        .map(|node| workflow_step_label(&node.step))
        .collect::<Vec<_>>()
        .join(" → ");
    if summary.is_empty() {
        "空工作流".into()
    } else if workflow.nodes.len() > 8 {
        format!("{summary} → …（共 {} 步）", workflow.nodes.len())
    } else {
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_urls_are_strictly_limited_to_public_raw_skill_files() {
        assert_eq!(
            github_raw_url("https://github.com/acme/tools/blob/main/skills/review/SKILL.md")
                .unwrap(),
            "https://raw.githubusercontent.com/acme/tools/main/skills/review/SKILL.md"
        );
        assert_eq!(
            github_raw_url("https://raw.githubusercontent.com/acme/tools/v1/SKILL.md").unwrap(),
            "https://raw.githubusercontent.com/acme/tools/v1/SKILL.md"
        );
        for bad in [
            "http://github.com/a/b/blob/main/SKILL.md",
            "https://github.com.evil.test/a/b/blob/main/SKILL.md",
            "https://github.com/a/b/blob/main/../outside/SKILL.md",
            "https://github.com/a/b/blob/main/README.md",
            "https://github.com/a/b/blob/main/SKILL.md?x=1",
            "https://raw.githubusercontent.com/a/b/v1/%2e%2e/SKILL.md",
        ] {
            assert!(github_raw_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn exported_catalog_matches_skill_digest_contract() {
        let skill = Skill {
            name: "demo-skill".into(),
            version: 3,
            description: "demo".into(),
            instructions: "Do {{input}}".into(),
        };
        let bytes = catalog_json(std::slice::from_ref(&skill)).unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["packages"][0]["digest"], skill_digest(&skill));
        assert_eq!(value["packages"][0]["version"], 3);
    }

    #[test]
    fn registry_parser_prefers_remote_and_dedupes_latest() {
        let body = serde_json::json!({
            "servers": [
                {"server": {"name": "a/old", "version": "1"}, "_meta": {"official": {"isLatest": false}}},
                {"server": {"name": "a/remote", "title": "Remote", "version": "2", "remotes": [{"type": "streamable-http", "url": "https://mcp.example.test/mcp"}]}, "_meta": {"official": {"isLatest": true}}},
                {"server": {"name": "a/local", "version": "1.2.3", "packages": [{"registryType": "npm", "identifier": "@acme/server", "version": "1.2.3", "environmentVariables": [{"name": "API_KEY", "isRequired": true}]}]}},
                {"server": {"name": "a/local", "version": "1.2.2", "packages": [{"registryType": "npm", "identifier": "@acme/server", "version": "1.2.2"}]}}
            ]
        });
        let items = parse_registry(&body.to_string().into_bytes()).unwrap();
        assert_eq!(items.len(), 2);
        assert!(items[0].is_http);
        assert_eq!(items[1].endpoint, "npx -y @acme/server@1.2.3");
        assert!(items[1].env[0].required);
    }

    #[test]
    fn matching_requires_every_token_and_sorts_installed_first() {
        let mut items = vec![
            MarketEntry {
                key: "a".into(),
                kind: MarketKind::Skills,
                item_id: "a".into(),
                title: "Alpha".into(),
                description: "code review".into(),
                meta: String::new(),
                source: String::new(),
                badge: String::new(),
                status: String::new(),
                icon: I::Package,
                installed: false,
                built_in: true,
                rank: 1,
                tags: vec![],
            },
            MarketEntry {
                key: "b".into(),
                kind: MarketKind::Skills,
                item_id: "b".into(),
                title: "Beta".into(),
                description: "code review".into(),
                meta: String::new(),
                source: String::new(),
                badge: String::new(),
                status: String::new(),
                icon: I::Package,
                installed: true,
                built_in: true,
                rank: 1,
                tags: vec![],
            },
        ];
        assert!(entry_matches(&items[0], "CODE review"));
        assert!(!entry_matches(&items[0], "code missing"));
        sort_entries(&mut items, MarketSort::Installed);
        assert_eq!(items[0].key, "b");
    }
}
