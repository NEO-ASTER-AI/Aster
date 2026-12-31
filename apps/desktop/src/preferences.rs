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
    pub dark: bool,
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
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            dark: false,
            width: 260.,
            fixed_sidebar: false,
            zoom: 0,
            collapsed: false,
            split_width: 556.,
            selected: None,
            host: String::new(),
            project: String::new(),
            servers: Vec::new(),
            send_on_enter: false,
            shortcut_overrides: BTreeMap::new(),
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
        let mut loaded: Preferences = path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default();
        if !loaded.width.is_finite() || !loaded.split_width.is_finite() {
            return Self::default();
        }
        loaded.width = loaded.width.clamp(224., 400.);
        if ![0, 85, 100, 115, 125, 150, 175, 200].contains(&loaded.zoom) {
            loaded.zoom = 0;
        }
        loaded.split_width = loaded.split_width.clamp(360., 1800.);
        let mut addresses = BTreeSet::new();
        loaded.servers.retain(|server| {
            !server.address.trim().is_empty() && addresses.insert(server.address.clone())
        });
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
    use super::layout_zoom;
    #[test]
    fn scale_tracks_available_space_without_compounding() {
        assert_eq!(layout_zoom(0, (1240., 820.), 1.), 1.);
        assert_eq!(layout_zoom(0, (2000., 720.), 1.), 1.);
        let wide = layout_zoom(0, (2000., 1062.), 1.);
        assert_eq!(wide, 1.275);
        assert_eq!(layout_zoom(0, (2000. / wide, 1062. / wide), wide), wide);
        assert_eq!(layout_zoom(125, (1240., 820.), 1.), 1.25);
    }
}
