//! Editable application shortcuts: stable action ids, default bindings, persisted
//! overrides and pure validation/conflict helpers.

use cpui::{Key, KeyCode, Mods, Shortcut, Ui};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Action {
    NewSession,
    NewUnscopedSession,
    CommandPalette,
    OpenProject,
    Settings,
    ToggleSidebar,
    FindInSession,
    PrevSession,
    NextSession,
    StashPrompt,
    OpenInbox,
    OpenWorkflows,
    OpenBrowser,
    ToggleInspector,
    SplitPane,
    NextPending,
    ApprovePending,
    RejectPending,
    Back,
    Forward,
}

const ACTIONS: [Action; 20] = [
    Action::NewSession,
    Action::NewUnscopedSession,
    Action::CommandPalette,
    Action::OpenProject,
    Action::Settings,
    Action::ToggleSidebar,
    Action::FindInSession,
    Action::PrevSession,
    Action::NextSession,
    Action::StashPrompt,
    Action::OpenInbox,
    Action::OpenWorkflows,
    Action::OpenBrowser,
    Action::ToggleInspector,
    Action::SplitPane,
    Action::NextPending,
    Action::ApprovePending,
    Action::RejectPending,
    Action::Back,
    Action::Forward,
];

impl Action {
    pub(crate) fn all() -> [Action; 20] {
        ACTIONS
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::NewSession => "new-session",
            Self::NewUnscopedSession => "new-unscoped-session",
            Self::CommandPalette => "command-palette",
            Self::OpenProject => "open-project",
            Self::Settings => "settings",
            Self::ToggleSidebar => "toggle-sidebar",
            Self::FindInSession => "find-in-session",
            Self::PrevSession => "prev-session",
            Self::NextSession => "next-session",
            Self::StashPrompt => "stash-prompt",
            Self::OpenInbox => "open-inbox",
            Self::OpenWorkflows => "open-workflows",
            Self::OpenBrowser => "open-browser",
            Self::ToggleInspector => "toggle-inspector",
            Self::SplitPane => "split-pane",
            Self::NextPending => "next-pending",
            Self::ApprovePending => "approve-pending",
            Self::RejectPending => "reject-pending",
            Self::Back => "back",
            Self::Forward => "forward",
        }
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        ACTIONS.into_iter().find(|action| action.key() == key)
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::NewSession => "新建会话",
            Self::NewUnscopedSession => "新建无项目会话",
            Self::CommandPalette => "搜索与命令面板",
            Self::OpenProject => "打开项目目录",
            Self::Settings => "打开偏好设置",
            Self::ToggleSidebar => "显示或隐藏侧边栏",
            Self::FindInSession => "查找",
            Self::PrevSession => "上一个会话",
            Self::NextSession => "下一个会话",
            Self::StashPrompt => "暂存当前输入",
            Self::OpenInbox => "打开收件箱",
            Self::OpenWorkflows => "打开工作流",
            Self::OpenBrowser => "打开浏览器",
            Self::ToggleInspector => "显示或隐藏侧边面板",
            Self::SplitPane => "分屏",
            Self::NextPending => "下一个待办",
            Self::ApprovePending => "允许当前待办一次",
            Self::RejectPending => "拒绝当前待办一次",
            Self::Back => "后退",
            Self::Forward => "前进",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::NewSession => "使用当前项目新建会话",
            Self::NewUnscopedSession => "新建无项目会话",
            Self::CommandPalette => "打开搜索与命令面板",
            Self::OpenProject => "登记并打开项目目录",
            Self::Settings => "打开偏好设置",
            Self::ToggleSidebar => "显示或隐藏侧边栏",
            Self::FindInSession => "设置内搜索设置，会话内查找",
            Self::PrevSession => "在当前项目筛选内切换到上一个会话",
            Self::NextSession => "在当前项目筛选内切换到下一个会话",
            Self::StashPrompt => "暂存当前输入",
            Self::OpenInbox => "打开收件箱",
            Self::OpenWorkflows => "打开工作流",
            Self::OpenBrowser => "打开浏览器",
            Self::ToggleInspector => "显示或隐藏侧边面板",
            Self::SplitPane => "在当前窗口新增一个分屏窗格",
            Self::NextPending => "按到达顺序在会话待办间循环并聚焦",
            Self::ApprovePending => "允许当前审批一次，不选择持久授权",
            Self::RejectPending => "拒绝当前审批一次，不选择持久拒绝",
            Self::Back => "后退到上一个位置",
            Self::Forward => "前进到下一个位置",
        }
    }

    pub(crate) fn keywords(self) -> &'static str {
        match self {
            Self::NewSession => "new session create chat 新建 会话",
            Self::NewUnscopedSession => "new unscoped session 无项目 会话",
            Self::CommandPalette => "command palette search 命令 面板 搜索",
            Self::OpenProject => "open project folder directory 项目 目录",
            Self::Settings => "settings preferences 偏好 设置",
            Self::ToggleSidebar => "toggle sidebar 侧栏 侧边栏 显示 隐藏",
            Self::FindInSession => "find search 查找 搜索",
            Self::PrevSession => "previous prev session 上一个 会话",
            Self::NextSession => "next session 下一个 会话",
            Self::StashPrompt => "stash prompt draft 暂存 输入 草稿",
            Self::OpenInbox => "inbox notifications 收件箱 通知",
            Self::OpenWorkflows => "workflows studio 工作流",
            Self::OpenBrowser => "browser web 浏览器",
            Self::ToggleInspector => "toggle inspector panel 侧边 面板 检查器",
            Self::SplitPane => "split pane 分屏 窗格 新增",
            Self::NextPending => "next pending todo approval question 下一个 待办 审批 提问",
            Self::ApprovePending => "approve allow once pending 允许 一次 审批 待办",
            Self::RejectPending => "reject deny once pending 拒绝 一次 审批 待办",
            Self::Back => "back history 后退",
            Self::Forward => "forward history 前进",
        }
    }
}

pub(crate) fn default_shortcut(action: Action) -> Shortcut {
    match action {
        Action::NewSession => Shortcut::command('n'),
        Action::NewUnscopedSession => Shortcut::command('n').shift(),
        Action::CommandPalette => Shortcut::command('k'),
        Action::OpenProject => Shortcut::command('o'),
        Action::Settings => Shortcut::command(','),
        Action::ToggleSidebar => Shortcut::command('b'),
        Action::FindInSession => Shortcut::command('f'),
        Action::PrevSession => Shortcut::command('[').shift(),
        Action::NextSession => Shortcut::command(']').shift(),
        // macOS text editors use Option + letters to enter characters.
        Action::StashPrompt if cfg!(target_os = "macos") => Shortcut::command('s').shift(),
        Action::StashPrompt => Shortcut::new('s').alt().shift(),
        Action::OpenInbox => Shortcut::command('i').shift(),
        Action::OpenWorkflows => Shortcut::command('w').shift(),
        Action::OpenBrowser => Shortcut::command('l').shift(),
        Action::ToggleInspector => Shortcut::command('j').shift(),
        Action::SplitPane => Shortcut::command('d').shift(),
        // Ctrl+Shift+J/N already belong to Inspector and New Unscoped Session
        // on non-Apple platforms. Keep those bindings and add Alt only there.
        Action::NextPending => pending_default('j'),
        Action::ApprovePending => pending_default('y'),
        Action::RejectPending => pending_default('n'),
        Action::Back => Shortcut::new(Key::Left).alt(),
        Action::Forward => Shortcut::new(Key::Right).alt(),
    }
}

fn pending_default(key: char) -> Shortcut {
    let requested = Shortcut::new(key).ctrl().shift();
    if !cfg!(target_os = "macos") && matches!(key, 'j' | 'n') {
        requested.alt()
    } else {
        requested
    }
}

/// Serializes a shortcut in CPUI's canonical text form, which `decode` reads back.
pub(crate) fn encode(shortcut: Shortcut) -> Option<String> {
    shortcut.to_text()
}

pub(crate) fn decode(text: &str) -> Option<Shortcut> {
    Shortcut::parse(text)
}

pub(crate) fn resolved_shortcut(overrides: &BTreeMap<String, String>, action: Action) -> Shortcut {
    overrides
        .get(action.key())
        .and_then(|text| decode(text))
        .filter(|shortcut| validate_candidate(*shortcut).is_ok())
        .unwrap_or_else(|| default_shortcut(action))
}

pub(crate) fn pressed(ui: &Ui<'_>, overrides: &BTreeMap<String, String>, action: Action) -> bool {
    ui.shortcut_pressed(resolved_shortcut(overrides, action))
}

pub(crate) fn display(overrides: &BTreeMap<String, String>, action: Action) -> String {
    resolved_shortcut(overrides, action).to_string()
}

pub(crate) fn is_customized(overrides: &BTreeMap<String, String>, action: Action) -> bool {
    resolved_shortcut(overrides, action) != default_shortcut(action)
}

/// A pure modifier never has a key code of its own in CPUI; control or whitespace
/// characters are the only modifier-only artifacts that can reach the recorder.
pub(crate) fn is_modifier_only(candidate: Shortcut) -> bool {
    matches!(candidate.key, KeyCode::Char(c) if c.is_control() || c.is_whitespace())
}

pub(crate) fn validate_candidate(candidate: Shortcut) -> Result<(), &'static str> {
    let Mods {
        cmd,
        ctrl,
        alt,
        shift,
    } = candidate.mods;
    match candidate.key {
        KeyCode::Char(c) => {
            if c.is_control() || c.is_whitespace() {
                return Err("这个按键不能作为快捷键。");
            }
            if !(cmd || ctrl || alt) {
                return Err("普通输入字符需搭配 Ctrl 或 Alt 作为快捷键，以免影响输入。");
            }
        }
        KeyCode::Named(Key::Escape) => return Err("Esc 用于取消录制，不能设为快捷键。"),
        KeyCode::Named(key) => {
            let function = matches!(
                key,
                Key::F1
                    | Key::F2
                    | Key::F3
                    | Key::F4
                    | Key::F5
                    | Key::F6
                    | Key::F7
                    | Key::F8
                    | Key::F9
                    | Key::F10
                    | Key::F11
                    | Key::F12
            );
            if !function && !(cmd || ctrl || alt || shift) {
                return Err("该按键需要搭配 Ctrl、Alt 或 Shift 使用。");
            }
        }
    }
    if candidate.to_text().is_none() {
        return Err("这个按键组合无法保存为快捷键。");
    }
    Ok(())
}

/// Validates a global hotkey: CPUI/Aster key rules plus Kettu's non-shift modifier requirement,
/// excluding OS-reserved combinations and Aster's in-window shortcuts.
pub(crate) fn validate_global_candidate(
    overrides: &BTreeMap<String, String>,
    candidate: Shortcut,
) -> Result<(), String> {
    validate_candidate(candidate).map_err(str::to_owned)?;
    if !(candidate.mods.cmd || candidate.mods.ctrl || candidate.mods.alt) {
        return Err("全局快捷键需搭配 Ctrl、Alt 或 Command 使用。".into());
    }
    if let Some(name) = reserved_name(candidate) {
        return Err(format!("{name}（系统保留）"));
    }
    if let Some(other) = Action::all()
        .into_iter()
        .find(|action| resolved_shortcut(overrides, *action) == candidate)
    {
        return Err(format!("与「{}」冲突", other.label()));
    }
    Ok(())
}

fn reserved_name(candidate: Shortcut) -> Option<&'static str> {
    let reserved = [
        (Shortcut::command('c'), "复制"),
        (Shortcut::command('v'), "粘贴"),
        (Shortcut::command('x'), "剪切"),
        (Shortcut::command('a'), "全选"),
        (Shortcut::command('z'), "撤销"),
        (Shortcut::command('z').shift(), "重做"),
        (Shortcut::new('q').ctrl(), "退出应用"),
        (Shortcut::command('q'), "退出应用"),
        (Shortcut::new('w').ctrl(), "关闭窗口"),
        (Shortcut::command('w'), "关闭窗口"),
        (Shortcut::new(Key::F4).alt(), "关闭窗口"),
    ];
    reserved
        .iter()
        .find(|(shortcut, _)| *shortcut == candidate)
        .map(|(_, name)| *name)
}

/// Returns the other action's Chinese label, or a reserved-key description.
pub(crate) fn find_conflict(
    overrides: &BTreeMap<String, String>,
    action: Action,
    candidate: Shortcut,
) -> Option<String> {
    if let Some(other) = ACTIONS
        .into_iter()
        .filter(|other| *other != action)
        .find(|other| resolved_shortcut(overrides, *other) == candidate)
    {
        return Some(other.label().to_owned());
    }
    reserved_name(candidate).map(|name| format!("{name}（系统保留）"))
}

pub(crate) fn with_override(
    overrides: &BTreeMap<String, String>,
    action: Action,
    shortcut: Shortcut,
) -> BTreeMap<String, String> {
    let mut next = overrides.clone();
    if shortcut == default_shortcut(action) {
        next.remove(action.key());
    } else if let Some(text) = encode(shortcut) {
        next.insert(action.key().to_owned(), text);
    }
    next
}

pub(crate) fn sanitize_overrides(overrides: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut clean = BTreeMap::new();
    for (key, value) in overrides {
        let Some(action) = Action::from_key(key) else {
            continue;
        };
        let Some(shortcut) = decode(value) else {
            continue;
        };
        if validate_candidate(shortcut).is_err() || shortcut == default_shortcut(action) {
            continue;
        }
        if let Some(text) = encode(shortcut) {
            clean.insert(key.clone(), text);
        }
    }
    clean
}

/// Validates and records a candidate, returning the next override map or a user-facing reason.
pub(crate) fn apply_recording(
    overrides: &BTreeMap<String, String>,
    action: Action,
    candidate: Shortcut,
) -> Result<BTreeMap<String, String>, String> {
    validate_candidate(candidate).map_err(|reason| reason.to_owned())?;
    if let Some(conflict) = find_conflict(overrides, action, candidate) {
        return Err(format!("与「{conflict}」冲突"));
    }
    Ok(with_override(overrides, action, candidate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui_test::{Harness, Setup};

    #[test]
    fn all_defaults_roundtrip_through_encoding() {
        for action in Action::all() {
            let shortcut = default_shortcut(action);
            let encoded = encode(shortcut).expect("default shortcut must encode");
            assert_eq!(
                decode(&encoded),
                Some(shortcut),
                "roundtrip failed for {action:?} ({encoded})"
            );
            assert_eq!(resolved_shortcut(&BTreeMap::new(), action), shortcut);
        }
    }

    #[test]
    fn pending_defaults_are_editable_and_do_not_rebind_existing_actions() {
        let empty = BTreeMap::new();
        for action in [
            Action::NextPending,
            Action::ApprovePending,
            Action::RejectPending,
        ] {
            let shortcut = default_shortcut(action);
            assert!(shortcut.mods.ctrl && shortcut.mods.shift);
            assert_eq!(find_conflict(&empty, action, shortcut), None);
            let custom = Shortcut::new(match action {
                Action::NextPending => 'u',
                Action::ApprovePending => 'i',
                Action::RejectPending => 'o',
                _ => unreachable!(),
            })
            .ctrl()
            .alt();
            let overrides = apply_recording(&empty, action, custom).expect("editable binding");
            assert_eq!(resolved_shortcut(&overrides, action), custom);
        }
        assert_eq!(
            default_shortcut(Action::ApprovePending),
            Shortcut::new('y').ctrl().shift()
        );
        if cfg!(target_os = "macos") {
            assert!(!default_shortcut(Action::NextPending).mods.alt);
            assert!(!default_shortcut(Action::RejectPending).mods.alt);
        } else {
            assert!(default_shortcut(Action::NextPending).mods.alt);
            assert!(default_shortcut(Action::RejectPending).mods.alt);
        }
    }

    #[test]
    fn split_pane_default_is_editable_and_taken_by_no_other_action() {
        let empty = BTreeMap::new();
        assert_eq!(
            default_shortcut(Action::SplitPane),
            Shortcut::command('d').shift()
        );
        assert_eq!(Action::from_key("split-pane"), Some(Action::SplitPane));
        assert_eq!(Action::all().len(), 20);
        assert_eq!(
            find_conflict(
                &empty,
                Action::SplitPane,
                default_shortcut(Action::SplitPane)
            ),
            None
        );
        for action in Action::all() {
            if action != Action::SplitPane {
                assert_ne!(
                    default_shortcut(action),
                    default_shortcut(Action::SplitPane),
                    "{action:?} must not own the split binding"
                );
            }
        }
        let custom = Shortcut::command('d').alt();
        let overrides =
            apply_recording(&empty, Action::SplitPane, custom).expect("editable binding");
        assert_eq!(resolved_shortcut(&overrides, Action::SplitPane), custom);
        assert!(is_customized(&overrides, Action::SplitPane));
    }

    #[test]
    fn cmd_and_ctrl_are_distinct_after_roundtrip() {
        let cmd = Shortcut {
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
            key: KeyCode::Char('k'),
        };
        let ctrl = Shortcut {
            mods: Mods {
                ctrl: true,
                ..Mods::default()
            },
            key: KeyCode::Char('k'),
        };
        assert_ne!(cmd, ctrl);
        let cmd_text = encode(cmd).expect("cmd shortcut encodes");
        let ctrl_text = encode(ctrl).expect("ctrl shortcut encodes");
        assert_ne!(cmd_text, ctrl_text);
        assert_eq!(decode(&cmd_text), Some(cmd));
        assert_eq!(decode(&ctrl_text), Some(ctrl));
    }

    #[test]
    fn validation_rejects_plain_characters_and_allows_function_keys() {
        assert!(validate_candidate(Shortcut::new('a')).is_err());
        assert!(validate_candidate(Shortcut::new('a').shift()).is_err());
        assert!(validate_candidate(Shortcut::command('a')).is_ok());
        assert!(validate_candidate(Shortcut::new('a').ctrl()).is_ok());
        assert!(validate_candidate(Shortcut::new(Key::F5)).is_ok());
        assert!(validate_candidate(Shortcut::new(Key::Left)).is_err());
        assert!(validate_candidate(Shortcut::new(Key::Left).alt()).is_ok());
        assert!(validate_candidate(Shortcut::new(Key::Escape)).is_err());
    }

    #[test]
    fn with_override_and_resolved_shortcut_track_deviations() {
        let empty = BTreeMap::new();
        let custom = Shortcut::command('m');
        let next = with_override(&empty, Action::NewSession, custom);
        assert_eq!(
            next.get(Action::NewSession.key()).map(String::as_str),
            encode(custom).as_deref()
        );
        assert_eq!(resolved_shortcut(&next, Action::NewSession), custom);
        assert_eq!(display(&next, Action::NewSession), custom.to_string());
        assert!(is_customized(&next, Action::NewSession));

        let reset = with_override(
            &next,
            Action::NewSession,
            default_shortcut(Action::NewSession),
        );
        assert!(reset.is_empty());
        assert_eq!(
            resolved_shortcut(&reset, Action::NewSession),
            default_shortcut(Action::NewSession)
        );
        assert!(!is_customized(&reset, Action::NewSession));
    }

    #[test]
    fn conflict_detection_reports_other_action_and_reserved_keys() {
        let empty = BTreeMap::new();
        let conflict = find_conflict(
            &empty,
            Action::NewSession,
            default_shortcut(Action::CommandPalette),
        );
        assert_eq!(conflict.as_deref(), Some("搜索与命令面板"));

        let overrides = with_override(&empty, Action::CommandPalette, Shortcut::command('m'));
        assert_eq!(
            find_conflict(&overrides, Action::NewSession, Shortcut::command('k')),
            None
        );
        assert_eq!(
            find_conflict(&overrides, Action::NewSession, Shortcut::command('m')).as_deref(),
            Some("搜索与命令面板")
        );

        for reserved in [
            Shortcut::command('c'),
            Shortcut::command('v'),
            Shortcut::command('x'),
            Shortcut::command('a'),
            Shortcut::command('z'),
            Shortcut::new('q').ctrl(),
            Shortcut::new('w').ctrl(),
            Shortcut::new(Key::F4).alt(),
        ] {
            assert!(
                find_conflict(&empty, Action::NewSession, reserved).is_some(),
                "reserved shortcut {reserved:?} must conflict"
            );
        }
    }

    #[test]
    fn apply_recording_rejects_invalid_and_conflicting_candidates() {
        let empty = BTreeMap::new();
        let rejected = apply_recording(&empty, Action::NewSession, Shortcut::new('x'));
        assert!(rejected.unwrap_err().contains("普通输入字符"));

        let reserved = apply_recording(&empty, Action::NewSession, Shortcut::command('c'));
        assert!(reserved.unwrap_err().contains("复制"));

        let conflicting = apply_recording(
            &empty,
            Action::NewSession,
            default_shortcut(Action::CommandPalette),
        );
        assert!(conflicting.unwrap_err().contains("搜索与命令面板"));

        let custom = Shortcut::command('n').alt();
        let next = apply_recording(&empty, Action::NewSession, custom).expect("valid shortcut");
        assert_eq!(resolved_shortcut(&next, Action::NewSession), custom);

        let reset = apply_recording(
            &next,
            Action::NewSession,
            default_shortcut(Action::NewSession),
        )
        .expect("default resets override");
        assert!(reset.is_empty());
    }

    #[test]
    fn sanitize_drops_unknown_invalid_and_default_overrides() {
        let mut dirty = BTreeMap::new();
        dirty.insert("unknown".to_owned(), "mod-k".to_owned());
        dirty.insert("new-session".to_owned(), "not a shortcut".to_owned());
        dirty.insert("new-unscoped-session".to_owned(), "a".to_owned());
        dirty.insert(
            "open-project".to_owned(),
            encode(default_shortcut(Action::OpenProject)).unwrap(),
        );
        dirty.insert("back".to_owned(), "mod-alt-b".to_owned());
        let clean = sanitize_overrides(&dirty);
        assert_eq!(clean.len(), 1);
        assert_eq!(clean.get("back").map(String::as_str), Some("mod-alt-b"));
    }

    struct Probe {
        overrides: BTreeMap<String, String>,
        hits: usize,
    }

    impl cpui::App for Probe {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if pressed(ui, &self.overrides, Action::NewSession) {
                self.hits += 1;
            }
        }
    }

    #[test]
    fn pressed_uses_resolved_override_instead_of_default() {
        let overrides = with_override(
            &BTreeMap::new(),
            Action::NewSession,
            Shortcut::command('n').alt(),
        );
        let mut window = Harness::with(Setup::new().size(400, 300), Probe { overrides, hits: 0 });
        window.shortcut(Shortcut::command('n'));
        assert_eq!(window.app.hits, 0);
        window.shortcut(Shortcut::command('n').alt());
        assert_eq!(window.app.hits, 1);
        window.shortcut(Shortcut::command('n').alt());
        assert_eq!(window.app.hits, 2);
    }
}
