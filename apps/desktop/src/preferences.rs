use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::mpsc,
};

#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SavedServer {
    pub address: String,
    pub name: String,
    pub sidebar: crate::navigation::SidebarLayout,
    pub selected: Option<String>,
    pub project: String,
}

impl SavedServer {
    pub fn label(&self) -> &str {
        if self.name.is_empty() {
            &self.address
        } else {
            &self.name
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Preferences {
    pub experience: crate::experience::Experience,
    pub bots: BTreeMap<String, Vec<crate::bots::Profile>>,
    pub dark: bool,
    pub follow_system: bool,
    pub start_blank: bool,
    pub width: f32,
    pub fixed_sidebar: bool,
    /// Manual zoom as a percentage, or zero for automatic sizing.
    pub zoom: u16,
    pub collapsed: bool,
    pub split_width: f32,
    pub selected: Option<String>,
    pub host: String,
    pub project: String,
    pub servers: Vec<SavedServer>,
    pub send_on_enter: bool,
    pub shortcut_overrides: BTreeMap<String, String>,
    pub tray_icon: bool,
    pub close_behavior: crate::desktop_integration::CloseBehavior,
    pub global_shortcut: String,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            experience: Default::default(),
            bots: BTreeMap::new(),
            dark: false,
            follow_system: false,
            start_blank: false,
            width: 272.,
            fixed_sidebar: false,
            zoom: 0,
            collapsed: false,
            split_width: 556.,
            selected: None,
            host: String::new(),
            project: String::new(),
            servers: Vec::new(),
            send_on_enter: true,
            shortcut_overrides: BTreeMap::new(),
            tray_icon: true,
            close_behavior: Default::default(),
            global_shortcut: String::new(),
        }
    }
}
fn path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("ASTER_SETTINGS") {
        return Some(path.into());
    }
    ProjectDirs::from("io.github", "NEO-ASTER-AI", "Aster")
        .map(|dirs| dirs.config_dir().join("desktop.toml"))
}
impl Preferences {
    pub fn load() -> Self {
        let loaded = path()
            .map(|path| Self::load_from(&path))
            .unwrap_or_default();
        Self::sanitize(loaded)
    }

    fn load_from(path: &std::path::Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn sanitize(mut loaded: Self) -> Self {
        if !loaded.width.is_finite() || !loaded.split_width.is_finite() {
            return Self::default();
        }
        loaded.width = loaded.width.clamp(224., 400.);
        if ![0, 85, 100, 115, 125, 150, 175, 200].contains(&loaded.zoom) {
            loaded.zoom = 0;
        }
        if ![0, 6, 15, 30].contains(&loaded.experience.toast_seconds) {
            loaded.experience.toast_seconds = 6;
        }
        loaded.split_width = loaded.split_width.clamp(360., 1800.);
        loaded.experience.chat_width =
            if loaded.experience.chat_width >= crate::experience::MIN_CHAT_WIDTH as u32 {
                loaded.experience.chat_width.min(4096)
            } else {
                0
            };
        let mut addresses = BTreeSet::new();
        loaded.servers.retain(|server| {
            !server.address.trim().is_empty() && addresses.insert(server.address.clone())
        });
        loaded.shortcut_overrides =
            crate::pages::shortcuts::sanitize_overrides(&loaded.shortcut_overrides);
        if !loaded.global_shortcut.is_empty() {
            loaded.global_shortcut = crate::pages::shortcuts::decode(&loaded.global_shortcut)
                .filter(|shortcut| {
                    crate::pages::shortcuts::validate_global_candidate(
                        &loaded.shortcut_overrides,
                        *shortcut,
                    )
                    .is_ok()
                })
                .and_then(crate::pages::shortcuts::encode)
                .unwrap_or_default();
        }
        loaded
    }
}
pub struct Saver {
    pub last: Preferences,
    sender: Option<mpsc::Sender<Preferences>>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Saver {
    pub fn new(last: Preferences) -> Self {
        let (tx, rx) = mpsc::channel::<Preferences>();
        let worker = std::thread::spawn(move || {
            let Some(path) = path() else { return };
            while let Ok(mut settings) = rx.recv() {
                while let Ok(more) = rx.recv_timeout(std::time::Duration::from_millis(200)) {
                    settings = more;
                }
                if let Some(dir) = path.parent()
                    && let Err(e) = std::fs::create_dir_all(dir)
                {
                    eprintln!("Settings directory: {e}");
                    continue;
                }
                if let Ok(data) = toml::to_string(&settings) {
                    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
                    if let Err(e) =
                        std::fs::write(&temp, data).and_then(|_| std::fs::rename(&temp, &path))
                    {
                        eprintln!("Settings save: {e}");
                    }
                }
            }
        });
        Self {
            last,
            sender: Some(tx),
            worker: Some(worker),
        }
    }
    pub fn update(&mut self, value: Preferences) {
        if self.last != value {
            self.last = value.clone();
            if let Some(tx) = &self.sender {
                let _ = tx.send(value);
            }
        }
    }
}
impl Drop for Saver {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(join) = self.worker.take() {
            let _ = join.join();
        }
    }
}

#[cfg(test)]
impl Saver {
    pub(crate) fn detached(last: Preferences) -> Self {
        Self {
            last,
            sender: None,
            worker: None,
        }
    }
}

pub fn layout_zoom(percent: u16, size: (f32, f32), current: f32) -> f32 {
    if percent > 0 {
        return percent as f32 / 100.;
    }
    let width = (size.0 * current).round();
    let height = (size.1 * current).round();
    let scale = (width / 1520.).min(height / 830.).clamp(1., 1.3);
    (scale * 40.).round() / 40.
}

#[cfg(test)]
mod tests {
    use super::{Preferences, layout_zoom};
    use crate::pages::shortcuts::{Action, default_shortcut, encode};

    #[test]
    fn scale_tracks_available_space_without_compounding() {
        assert_eq!(layout_zoom(0, (1240., 820.), 1.), 1.);
        assert_eq!(layout_zoom(0, (2000., 720.), 1.), 1.);
        let wide = layout_zoom(0, (2000., 1062.), 1.);
        assert_eq!(wide, 1.275);
        assert_eq!(layout_zoom(0, (2000. / wide, 1062. / wide), wide), wide);
        assert_eq!(layout_zoom(125, (1240., 820.), 1.), 1.25);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn toml_roundtrip_keeps_send_on_enter_and_shortcut_overrides() {
        let mut prefs = Preferences::default();
        prefs.send_on_enter = true;
        prefs
            .shortcut_overrides
            .insert("new-session".into(), "mod-shift-n".into());
        prefs
            .shortcut_overrides
            .insert("back".into(), "mod-alt-b".into());
        let text = toml::to_string(&prefs).expect("serialize preferences");
        let loaded: Preferences = toml::from_str(&text).expect("deserialize preferences");
        assert!(loaded.send_on_enter);
        assert_eq!(loaded.shortcut_overrides, prefs.shortcut_overrides);
        assert_eq!(loaded.width, prefs.width);
        assert_eq!(loaded.zoom, prefs.zoom);
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let loaded: Preferences =
            toml::from_str("send_on_enter = true\n").expect("old settings file");
        assert!(loaded.send_on_enter);
        assert!(loaded.shortcut_overrides.is_empty());
        assert!(!loaded.dark);
        assert_eq!(loaded.experience.toast_seconds, 6);
        assert!(loaded.experience.completed);
        assert!(loaded.experience.show_activity_time);
        assert!(loaded.experience.auto_follow_session);
        assert!(loaded.experience.show_overview);
        assert!(loaded.experience.show_documents);
        assert!(loaded.experience.show_automations);
        assert!(loaded.experience.show_extensions);
        assert!(loaded.experience.show_usage);
        let legacy: Preferences =
            toml::from_str("dark = true\n").expect("legacy config without send_on_enter");
        assert!(legacy.send_on_enter);
    }

    #[test]
    fn dragged_chat_width_sanitizes_and_roundtrips() {
        let mut prefs = Preferences::default();
        prefs.experience.chat_width = 840;
        let text = toml::to_string(&prefs).expect("serialize preferences");
        let loaded = Preferences::sanitize(toml::from_str(&text).expect("deserialize preferences"));
        assert_eq!(loaded.experience.chat_width, 840);

        for invalid in [0, 479] {
            let mut dirty = Preferences::default();
            dirty.experience.chat_width = invalid;
            assert_eq!(Preferences::sanitize(dirty).experience.chat_width, 0);
        }
        let mut huge = Preferences::default();
        huge.experience.chat_width = 50_000;
        assert_eq!(Preferences::sanitize(huge).experience.chat_width, 4096);
    }

    #[test]
    fn old_experience_config_keeps_compact_sidebar() {
        let loaded: Preferences = toml::from_str(
            "dark = true\n[experience]\ncompact_sidebar = true\ncompleted = false\n",
        )
        .expect("old experience config");
        assert!(loaded.dark);
        assert!(loaded.experience.compact_sidebar);
        assert!(!loaded.experience.completed);
        assert_eq!(loaded.experience.toast_seconds, 6);
    }

    #[test]
    fn notification_toast_seconds_persist_and_fall_back() {
        let mut prefs = Preferences::default();
        prefs.experience.toast_seconds = 15;
        let text = toml::to_string(&prefs).expect("serialize preferences");
        let loaded: Preferences = toml::from_str(&text).expect("deserialize preferences");
        assert_eq!(loaded.experience.toast_seconds, 15);

        for valid in [0, 6, 15, 30] {
            let mut prefs = Preferences::default();
            prefs.experience.toast_seconds = valid;
            assert_eq!(Preferences::sanitize(prefs).experience.toast_seconds, valid);
        }
        for invalid in [1, 7, 60, u16::MAX] {
            let mut prefs = Preferences::default();
            prefs.experience.toast_seconds = invalid;
            assert_eq!(Preferences::sanitize(prefs).experience.toast_seconds, 6);
        }

        let dir = tempfile::tempdir().expect("temp settings directory");
        let file = dir.path().join("desktop.toml");
        std::fs::write(
            &file,
            "[experience]\ntoast_seconds = 42\ncompleted = false\n",
        )
        .expect("write settings file");
        let loaded = Preferences::sanitize(Preferences::load_from(&file));
        assert_eq!(loaded.experience.toast_seconds, 6);
        assert!(!loaded.experience.completed);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn sanitize_drops_dirty_shortcut_overrides() {
        let mut loaded = Preferences::default();
        loaded.send_on_enter = true;
        loaded
            .shortcut_overrides
            .insert("unknown-action".into(), "mod-k".into());
        loaded
            .shortcut_overrides
            .insert("new-session".into(), "not a shortcut".into());
        loaded
            .shortcut_overrides
            .insert("new-unscoped-session".into(), "a".into());
        loaded.shortcut_overrides.insert(
            "open-project".into(),
            encode(default_shortcut(Action::OpenProject)).unwrap(),
        );
        loaded
            .shortcut_overrides
            .insert("back".into(), "mod-alt-b".into());
        let clean = Preferences::sanitize(loaded);
        assert!(clean.send_on_enter);
        assert_eq!(clean.shortcut_overrides.len(), 1);
        assert_eq!(
            clean.shortcut_overrides.get("back").map(String::as_str),
            Some("mod-alt-b")
        );
    }
}
