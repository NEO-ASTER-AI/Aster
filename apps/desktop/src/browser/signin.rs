//! Bring sign-in cookies from the user's other browsers into the isolated session
//! browser. Source databases are copied before opening and never modified. Cookie
//! values stay in memory, are never logged, and are never persisted by Aster.
use aes::{Aes128, Block, cipher::BlockDecrypt, cipher::KeyInit};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
#[cfg(target_os = "macos")]
use std::process::{Command, Stdio};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::{Ipv4Addr, Ipv6Addr},
    path::{Component, Path, PathBuf},
};

const WINDOWS_EPOCH_OFFSET: i64 = 11_644_473_600;
const HOST_DIGEST_VERSION: i64 = 24;
const RECENT_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const SECONDS_LIMIT: i64 = 100_000_000_000;
const MAX_COOKIES: usize = 20_000;
const MAX_DB_BYTES: u64 = 512 * 1024 * 1024;
const MAX_STATE_BYTES: u64 = 32 * 1024 * 1024;

// Second-level suffixes under which a registrable domain needs three labels.
// Kept deliberately small and local so cookie grouping needs no network lookup.
const MULTI_SUFFIXES: &[&str] = &[
    "ac.uk",
    "appspot.com",
    "co.ae",
    "co.id",
    "co.il",
    "co.in",
    "co.jp",
    "co.kr",
    "co.nz",
    "co.th",
    "co.uk",
    "co.za",
    "com.au",
    "com.br",
    "com.cn",
    "com.hk",
    "com.mx",
    "com.my",
    "com.ph",
    "com.sa",
    "com.sg",
    "com.tr",
    "com.tw",
    "com.vn",
    "edu.cn",
    "firebaseapp.com",
    "github.io",
    "gitlab.io",
    "gov.cn",
    "gov.uk",
    "herokuapp.com",
    "net.au",
    "net.cn",
    "net.in",
    "netlify.app",
    "ngrok-free.app",
    "ngrok.io",
    "or.jp",
    "org.au",
    "org.cn",
    "org.hk",
    "org.tw",
    "org.uk",
    "pages.dev",
    "trycloudflare.com",
    "vercel.app",
    "web.app",
    "workers.dev",
];

const EMAIL: &[&str] = &[
    "fastmail.com",
    "gmail.com",
    "hey.com",
    "hotmail.com",
    "icloud.com",
    "live.com",
    "mail.com",
    "outlook.com",
    "proton.me",
    "protonmail.com",
    "qq.com",
    "yahoo.com",
    "yandex.com",
    "126.com",
    "163.com",
];
const BANKING: &[&str] = &[
    "abchina.com",
    "alipay.com",
    "amex.com",
    "boc.cn",
    "ccb.com",
    "chase.com",
    "citi.com",
    "coinbase.com",
    "icbc.com.cn",
    "kraken.com",
    "paypal.com",
    "stripe.com",
    "wise.com",
];
const SSO: &[&str] = &[
    "1password.com",
    "apple.com",
    "auth0.com",
    "bitwarden.com",
    "dashlane.com",
    "duosecurity.com",
    "jumpcloud.com",
    "lastpass.com",
    "microsoftonline.com",
    "okta.com",
    "onelogin.com",
    "pingidentity.com",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SameSite {
    Unspecified,
    NoRestriction,
    Lax,
    Strict,
}

/// `expires` is Unix seconds (None for a session cookie); `last_used` is Unix ms.
/// Deliberately does not implement `Debug`, which could print cookie values.
#[derive(Clone)]
pub(crate) struct BroughtCookie {
    pub host: String,
    pub name: String,
    pub value: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub expires: Option<f64>,
    pub same_site: SameSite,
    pub last_used: i64,
}

impl BroughtCookie {
    /// Converts to CDP `Network.setCookie` parameters, refusing expired or
    /// malformed cookies and `SameSite=None` without `Secure`.
    pub(crate) fn to_cdp(&self, now_secs: f64) -> Option<Value> {
        if self
            .expires
            .is_some_and(|exp| !exp.is_finite() || exp <= now_secs)
        {
            return None;
        }
        let domain_cookie = self.host.starts_with('.');
        let bare = self.host.trim_start_matches('.').to_ascii_lowercase();
        if !valid_host_name(&bare)
            || bare.parse::<Ipv4Addr>().is_ok()
            || self.name.is_empty()
            || self.name.len() > 1024
            || self
                .name
                .chars()
                .any(|c| c.is_control() || matches!(c, ';' | ',' | '='))
            || self.value.len() > 16_384
            || self.value.contains(['\0', '\r', '\n'])
        {
            return None;
        }
        let path = if self.path.starts_with('/') {
            self.path.as_str()
        } else {
            "/"
        };
        let mut base = url::Url::parse(&format!(
            "{}://{bare}",
            if self.secure { "https" } else { "http" }
        ))
        .ok()?;
        base.set_path(path);
        let mut out = json!({
            "url": base.as_str(),
            "name": self.name,
            "value": self.value,
            "path": path,
            "secure": self.secure,
            "httpOnly": self.http_only,
        });
        if domain_cookie {
            out["domain"] = json!(format!(".{bare}"));
        }
        let same_site = match self.same_site {
            SameSite::Unspecified => None,
            SameSite::NoRestriction if self.secure => Some("None"),
            SameSite::NoRestriction => None,
            SameSite::Lax => Some("Lax"),
            SameSite::Strict => Some("Strict"),
        };
        if let Some(value) = same_site {
            out["sameSite"] = json!(value);
        }
        if let Some(exp) = self.expires {
            out["expires"] = json!(exp);
        }
        Some(out)
    }
}

fn valid_host_name(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && !host.starts_with('.')
        && !host.ends_with('.')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && host
            .split('.')
            .all(|label| !label.is_empty() && label.len() <= 63)
}

pub(crate) fn site_of(host: &str) -> Option<String> {
    let name = host
        .trim()
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if name.is_empty()
        || name == "localhost"
        || name.ends_with(".localhost")
        || name.parse::<Ipv4Addr>().is_ok()
        || name.parse::<Ipv6Addr>().is_ok()
        || !valid_host_name(&name)
    {
        return None;
    }
    let parts: Vec<&str> = name.split('.').collect();
    if parts.len() < 2 {
        return None;
    }
    let last_two = parts[parts.len() - 2..].join(".");
    let take = if MULTI_SUFFIXES.contains(&last_two.as_str()) && parts.len() >= 3 {
        3
    } else {
        2
    };
    Some(parts[parts.len() - take..].join("."))
}

fn bare_site_label(site: &str) -> &str {
    site.split('.').next().unwrap_or(site)
}

pub(crate) fn is_google_site(site: &str) -> bool {
    bare_site_label(site) == "google" || matches!(site, "youtube.com" | "gmail.com")
}

fn site_kind(site: &str) -> Option<&'static str> {
    if EMAIL.contains(&site) {
        Some("email")
    } else if BANKING.contains(&site) || bare_site_label(site).contains("bank") {
        Some("banking")
    } else if SSO.contains(&site) {
        Some("sso")
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SiteGroup {
    Recent,
    Held,
    Google,
    Other,
}

pub(crate) struct SignInSite {
    pub site: String,
    pub group: SiteGroup,
    pub kind: Option<&'static str>,
}

fn sign_in_sites<'a>(
    cookies: impl Iterator<Item = &'a BroughtCookie>,
    now_secs: f64,
) -> Vec<SignInSite> {
    let now_ms = (now_secs * 1000.0) as i64;
    let mut found: BTreeMap<String, (i64, bool)> = BTreeMap::new();
    for cookie in cookies {
        if !cookie.http_only || cookie.expires.is_some_and(|exp| exp <= now_secs) {
            continue;
        }
        let Some(site) = site_of(&cookie.host) else {
            continue;
        };
        let entry = found.entry(site).or_insert((0, false));
        entry.0 = entry.0.max(cookie.last_used);
        if cookie.same_site != SameSite::NoRestriction {
            entry.1 = true;
        }
    }
    let mut sites: Vec<SignInSite> = found
        .into_iter()
        .map(|(site, (last_used, same_site_only))| {
            let kind = site_kind(&site);
            let group = if is_google_site(&site) {
                SiteGroup::Google
            } else if kind.is_some() {
                SiteGroup::Held
            } else if same_site_only && now_ms.saturating_sub(last_used) <= RECENT_MS {
                SiteGroup::Recent
            } else {
                SiteGroup::Other
            };
            SignInSite { site, group, kind }
        })
        .collect();
    sites.sort_by(|a, b| a.site.cmp(&b.site));
    sites
}

pub(crate) fn bringable(sites: &[String]) -> BTreeSet<String> {
    sites
        .iter()
        .take(1000)
        .filter_map(|s| {
            let site = site_of(s)?;
            (!is_google_site(&site)).then_some(site)
        })
        .collect()
}

pub(crate) fn in_sites(host: &str, chosen: &BTreeSet<String>) -> bool {
    site_of(host).is_some_and(|site| !is_google_site(&site) && chosen.contains(&site))
}

/// Sites that currently hold at least one cookie in the session browser jar.
pub(crate) fn sites_with_cookies(jar: &Value) -> BTreeSet<String> {
    jar["cookies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|cookie| cookie["domain"].as_str())
        .filter_map(site_of)
        .collect()
}

/// CDP `Network.deleteCookies` parameters for every cookie belonging to `site`.
pub(crate) fn site_cookie_deletions(jar: &Value, site: &str) -> Vec<Value> {
    let Some(target) = site_of(site) else {
        return Vec::new();
    };
    jar["cookies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|cookie| {
            let domain = cookie["domain"].as_str()?;
            let name = cookie["name"].as_str()?;
            if site_of(domain).as_deref() != Some(target.as_str()) || name.is_empty() {
                return None;
            }
            Some(json!({
                "name": name,
                "domain": domain,
                "path": cookie["path"].as_str().filter(|p| p.starts_with('/')).unwrap_or("/"),
            }))
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SourceKind {
    Chromium,
    Firefox,
    Safari,
}

struct BrowserDef {
    id: &'static str,
    name: &'static str,
    kind: SourceKind,
    roots: Vec<PathBuf>,
    keychain_service: Option<&'static str>,
    unavailable: Option<&'static str>,
}

const WINDOWS_LOCKED: &str = "Windows 上 Chrome / Edge 的 Cookie 受应用绑定加密保护，外部程序无法直接解密。可导入 Firefox 登录，或在会话浏览器中手动登录。";
const LINUX_KEYRING: &str = "Linux 上 Chromium 浏览器的 Cookie 密钥由系统钥匙串或密钥门户保护，暂不支持直接解密。可导入 Firefox 登录，或在会话浏览器中手动登录。";
const SAFARI_LOCKED: &str =
    "Safari 的 Cookie 受 macOS 完全磁盘访问权限保护，无法直接读取。请使用「在会话浏览器中登录」。";

fn home_dir() -> PathBuf {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn browser_defs() -> Vec<BrowserDef> {
    let home = home_dir();
    if cfg!(target_os = "macos") {
        let support = home.join("Library").join("Application Support");
        let chromium = |id, name, sub, service| BrowserDef {
            id,
            name,
            kind: SourceKind::Chromium,
            roots: vec![support.join(sub)],
            keychain_service: Some(service),
            unavailable: None,
        };
        return vec![
            chromium(
                "chrome",
                "Google Chrome",
                "Google/Chrome",
                "Chrome Safe Storage",
            ),
            chromium("arc", "Arc", "Arc/User Data", "Arc Safe Storage"),
            chromium(
                "edge",
                "Microsoft Edge",
                "Microsoft Edge",
                "Microsoft Edge Safe Storage",
            ),
            chromium(
                "brave",
                "Brave",
                "BraveSoftware/Brave-Browser",
                "Brave Safe Storage",
            ),
            BrowserDef {
                id: "firefox",
                name: "Firefox",
                kind: SourceKind::Firefox,
                roots: vec![support.join("Firefox")],
                keychain_service: None,
                unavailable: None,
            },
            BrowserDef {
                id: "safari",
                name: "Safari",
                kind: SourceKind::Safari,
                roots: Vec::new(),
                keychain_service: None,
                unavailable: Some(SAFARI_LOCKED),
            },
        ];
    }
    if cfg!(windows) {
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Local"));
        let roaming = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        let chromium = |id, name, sub| BrowserDef {
            id,
            name,
            kind: SourceKind::Chromium,
            roots: vec![local.join(sub)],
            keychain_service: None,
            unavailable: Some(WINDOWS_LOCKED),
        };
        return vec![
            chromium("chrome", "Google Chrome", "Google/Chrome/User Data"),
            chromium("edge", "Microsoft Edge", "Microsoft/Edge/User Data"),
            BrowserDef {
                id: "firefox",
                name: "Firefox",
                kind: SourceKind::Firefox,
                roots: vec![roaming.join("Mozilla/Firefox")],
                keychain_service: None,
                unavailable: None,
            },
        ];
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let chromium = |id, name, sub| BrowserDef {
        id,
        name,
        kind: SourceKind::Chromium,
        roots: vec![config.join(sub)],
        keychain_service: None,
        unavailable: Some(LINUX_KEYRING),
    };
    vec![
        chromium("chrome", "Google Chrome", "google-chrome"),
        chromium("edge", "Microsoft Edge", "microsoft-edge"),
        BrowserDef {
            id: "firefox",
            name: "Firefox",
            kind: SourceKind::Firefox,
            roots: vec![
                home.join(".mozilla/firefox"),
                home.join("snap/firefox/common/.mozilla/firefox"),
                home.join(".var/app/org.mozilla.firefox/.mozilla/firefox"),
                config.join("mozilla/firefox"),
            ],
            keychain_service: None,
            unavailable: None,
        },
    ]
}

pub(crate) struct ProfileInfo {
    pub id: String,
    pub name: String,
    pub email: Option<String>,
    pub sites: usize,
}

pub(crate) struct SourceInfo {
    pub id: String,
    pub name: String,
    pub unavailable: Option<&'static str>,
    pub keychain: bool,
    pub profiles: Vec<ProfileInfo>,
}

struct ProfilePlace {
    id: String,
    name: String,
    email: Option<String>,
    db: PathBuf,
}

fn clean_text(raw: &str, max: usize) -> String {
    raw.chars().filter(|c| !c.is_control()).take(max).collect()
}

fn is_profile_folder(id: &str) -> bool {
    !id.is_empty() && id.len() <= 200 && id != "." && id != ".." && !id.contains(['/', '\\', '\0'])
}

fn read_text_capped(path: &Path, max: u64) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn first_existing(paths: &[PathBuf]) -> Option<PathBuf> {
    paths.iter().find(|p| p.is_file()).cloned()
}

fn chromium_places(root: &Path) -> Vec<ProfilePlace> {
    let Some(text) = read_text_capped(&root.join("Local State"), MAX_STATE_BYTES) else {
        return Vec::new();
    };
    let Ok(state) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let Some(cache) = state["profile"]["info_cache"].as_object() else {
        return Vec::new();
    };
    let order: Vec<&str> = state["profile"]["last_active_profiles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut places: Vec<(usize, f64, ProfilePlace)> = Vec::new();
    for (id, info) in cache {
        if !is_profile_folder(id) {
            continue;
        }
        let Some(db) = first_existing(&[
            root.join(id).join("Network/Cookies"),
            root.join(id).join("Cookies"),
        ]) else {
            continue;
        };
        let name = info["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| clean_text(s, 200))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| id.clone());
        let email = info["user_name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| clean_text(s, 200))
            .filter(|s| !s.is_empty());
        let active = info["active_time"].as_f64().unwrap_or(0.0);
        let rank = order
            .iter()
            .position(|known| *known == id)
            .unwrap_or(usize::MAX);
        places.push((
            rank,
            -active,
            ProfilePlace {
                id: id.clone(),
                name,
                email,
                db,
            },
        ));
    }
    places.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    places.into_iter().map(|(_, _, p)| p).collect()
}

fn parse_ini(text: &str) -> Vec<(String, BTreeMap<String, String>)> {
    let mut out: Vec<(String, BTreeMap<String, String>)> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with([';', '#']) {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && line.len() > 2 {
            out.push((line[1..line.len() - 1].to_owned(), BTreeMap::new()));
        } else if let Some((key, value)) = line.split_once('=')
            && let Some((_, map)) = out.last_mut()
            && !key.trim().is_empty()
        {
            map.insert(key.trim().to_owned(), value.trim().to_owned());
        }
    }
    out
}

fn relative_inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut out = root.to_path_buf();
    for part in Path::new(rel).components() {
        match part {
            Component::Normal(name) => out.push(name),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (out != root).then_some(out)
}

fn firefox_places(root: &Path) -> Vec<ProfilePlace> {
    let Some(ini) = read_text_capped(&root.join("profiles.ini"), 1024 * 1024) else {
        return Vec::new();
    };
    let sections = parse_ini(&ini);
    let install_defaults: BTreeSet<String> = sections
        .iter()
        .filter(|(name, _)| name.starts_with("Install"))
        .filter_map(|(_, map)| map.get("Default").cloned())
        .collect();
    let mut places: Vec<(bool, ProfilePlace)> = Vec::new();
    for (section, map) in &sections {
        let is_profile = section
            .strip_prefix("Profile")
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
        let Some(id) = map.get("Path") else { continue };
        if !is_profile || id.is_empty() {
            continue;
        }
        let is_relative = map.get("IsRelative").map(String::as_str) != Some("0");
        let dir = if is_relative {
            relative_inside(root, id)
        } else {
            let p = PathBuf::from(id);
            p.is_absolute().then_some(p)
        };
        let Some(dir) = dir else { continue };
        let name = map
            .get("Name")
            .map(|s| clean_text(s, 200))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| id.clone());
        let default =
            install_defaults.contains(id) || map.get("Default").map(String::as_str) == Some("1");
        places.push((
            default,
            ProfilePlace {
                id: id.clone(),
                name,
                email: None,
                db: dir.join("cookies.sqlite"),
            },
        ));
    }
    places.sort_by_key(|a| std::cmp::Reverse(a.0));
    places
        .into_iter()
        .map(|(_, p)| p)
        .filter(|p| p.db.is_file())
        .collect()
}

fn root_of(def: &BrowserDef) -> Option<PathBuf> {
    let marker = match def.kind {
        SourceKind::Chromium => "Local State",
        SourceKind::Firefox => "profiles.ini",
        SourceKind::Safari => return None,
    };
    def.roots
        .iter()
        .find(|root| root.join(marker).is_file())
        .cloned()
}

fn places(def: &BrowserDef, root: &Path) -> Vec<ProfilePlace> {
    match def.kind {
        SourceKind::Chromium => chromium_places(root),
        SourceKind::Firefox => firefox_places(root),
        SourceKind::Safari => Vec::new(),
    }
}

fn with_db_copy<T>(db: &Path, use_copy: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    let meta = std::fs::metadata(db).context("找不到 Cookie 数据库。")?;
    ensure!(meta.len() <= MAX_DB_BYTES, "Cookie 数据库过大。");
    let dir = tempfile::Builder::new().prefix("aster-signin-").tempdir()?;
    let copy = dir.path().join("cookies.sqlite");
    std::fs::copy(db, &copy).context("无法复制 Cookie 数据库。")?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let side = PathBuf::from(format!("{}{}", db.display(), suffix));
        if side.is_file() {
            let _ = std::fs::copy(&side, format!("{}{}", copy.display(), suffix));
        }
    }
    // Open our private copy read-write so SQLite can recover the copied WAL, then
    // enforce query_only so no statement can modify even the copy. The source
    // browser's files are never opened.
    let conn = Connection::open(&copy).context("无法打开 Cookie 副本。")?;
    conn.execute_batch("PRAGMA query_only = ON; PRAGMA busy_timeout = 2000;")?;
    use_copy(&conn)
}

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

struct CookieRow {
    meta: BroughtCookie, // `value` is left empty here; values live in `plain` or `encrypted`
    plain: String,
    encrypted: Vec<u8>,
}

fn chromium_same_site(value: i64) -> SameSite {
    match value {
        0 => SameSite::NoRestriction,
        1 => SameSite::Lax,
        2 => SameSite::Strict,
        _ => SameSite::Unspecified,
    }
}

fn firefox_same_site(value: i64) -> SameSite {
    match value {
        1 => SameSite::Lax,
        2 => SameSite::Strict,
        _ => SameSite::Unspecified,
    }
}

fn meta_rows(conn: &Connection, kind: SourceKind) -> Result<(i64, Vec<CookieRow>)> {
    let mut out = Vec::new();
    match kind {
        SourceKind::Chromium => {
            let mut columns = BTreeSet::new();
            let mut stmt = conn.prepare("PRAGMA table_info(cookies)")?;
            let names = stmt.query_map([], |row| row.get::<_, String>(1))?;
            for name in names {
                columns.insert(name?);
            }
            let persistent = if columns.contains("is_persistent") {
                "is_persistent"
            } else if columns.contains("has_expires") {
                "has_expires"
            } else {
                "1"
            };
            let used = if columns.contains("last_access_utc") {
                "max(last_access_utc, creation_utc)"
            } else if columns.contains("creation_utc") {
                "creation_utc"
            } else {
                "0"
            };
            let samesite = if columns.contains("samesite") {
                "samesite"
            } else {
                "-1"
            };
            let partition_filter = if columns.contains("top_frame_site_key") {
                "WHERE top_frame_site_key = ''"
            } else {
                ""
            };
            let sql = format!(
                "SELECT host_key, name, value, encrypted_value, path, \
                 CAST(expires_utc / 1000000.0 - {WINDOWS_EPOCH_OFFSET} AS REAL), {persistent}, \
                 is_secure, is_httponly, {samesite}, \
                 CAST({used} / 1000.0 - {} AS REAL) \
                 FROM cookies {partition_filter} LIMIT 100000",
                WINDOWS_EPOCH_OFFSET * 1000
            );
            let version: i64 = conn
                .query_row("SELECT value FROM meta WHERE key = 'version'", [], |row| {
                    row.get::<_, String>(0)
                })
                .ok()
                .and_then(|s| s.parse().ok())
                .or_else(|| {
                    conn.query_row("SELECT value FROM meta WHERE key = 'version'", [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .ok()
                })
                .unwrap_or(0);
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |row| {
                let exp: f64 = row.get(5)?;
                let persistent: i64 = row.get(6)?;
                let samesite: i64 = row.get(9)?;
                let last_ms: f64 = row.get(10)?;
                Ok(CookieRow {
                    meta: BroughtCookie {
                        host: row.get(0)?,
                        name: row.get(1)?,
                        value: String::new(),
                        path: row.get(4)?,
                        secure: row.get(7)?,
                        http_only: row.get(8)?,
                        expires: (persistent == 1).then_some(exp),
                        same_site: chromium_same_site(samesite),
                        last_used: last_ms.max(0.0) as i64,
                    },
                    plain: row.get(2)?,
                    encrypted: row.get(3)?,
                })
            })?;
            for row in rows {
                out.push(row?);
            }
            Ok((version, out))
        }
        SourceKind::Firefox => {
            let mut columns = BTreeSet::new();
            let mut stmt = conn.prepare("PRAGMA table_info(moz_cookies)")?;
            let names = stmt.query_map([], |row| row.get::<_, String>(1))?;
            for name in names {
                columns.insert(name?);
            }
            let filter = if columns.contains("originAttributes") {
                "WHERE originAttributes = ''"
            } else {
                ""
            };
            let sql = format!(
                "SELECT host, name, value, path, expiry, isSecure, isHttpOnly, sameSite, lastAccessed \
                 FROM moz_cookies {filter} LIMIT 100000"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |row| {
                let expiry: i64 = row.get(4)?;
                let exp = if expiry > SECONDS_LIMIT {
                    expiry / 1000
                } else {
                    expiry
                };
                let last_us: i64 = row.get(8)?;
                Ok(CookieRow {
                    meta: BroughtCookie {
                        host: row.get(0)?,
                        name: row.get(1)?,
                        value: String::new(),
                        path: row.get(3)?,
                        secure: row.get::<_, i64>(5)? == 1,
                        http_only: row.get::<_, i64>(6)? == 1,
                        expires: Some(exp as f64),
                        same_site: firefox_same_site(row.get(7)?),
                        last_used: (last_us / 1000).max(0),
                    },
                    plain: row.get(2)?,
                    encrypted: Vec::new(),
                })
            })?;
            for row in rows {
                out.push(row?);
            }
            Ok((0, out))
        }
        SourceKind::Safari => bail!("不支持直接读取 Safari Cookie。"),
    }
}

fn summaries(rows: &[CookieRow]) -> Vec<SignInSite> {
    sign_in_sites(rows.iter().map(|r| &r.meta), now_secs())
}

pub(crate) fn default_picks(sites: &[SignInSite]) -> Vec<String> {
    sites
        .iter()
        .filter(|s| s.group == SiteGroup::Recent)
        .map(|s| s.site.clone())
        .collect()
}

pub(crate) fn list_sources() -> Vec<SourceInfo> {
    let mut sources = Vec::new();
    for def in browser_defs() {
        if def.kind == SourceKind::Safari {
            if Path::new("/Applications/Safari.app").is_dir() {
                sources.push(SourceInfo {
                    id: def.id.to_owned(),
                    name: def.name.to_owned(),
                    unavailable: def.unavailable,
                    keychain: false,
                    profiles: Vec::new(),
                });
            }
            continue;
        }
        let Some(root) = root_of(&def) else { continue };
        if def.unavailable.is_some() {
            sources.push(SourceInfo {
                id: def.id.to_owned(),
                name: def.name.to_owned(),
                unavailable: def.unavailable,
                keychain: false,
                profiles: Vec::new(),
            });
            continue;
        }
        let mut profiles = Vec::new();
        for place in places(&def, &root) {
            if let Ok((_, rows)) = with_db_copy(&place.db, |c| meta_rows(c, def.kind)) {
                profiles.push(ProfileInfo {
                    id: place.id,
                    name: place.name,
                    email: place.email,
                    sites: summaries(&rows).len(),
                });
            }
        }
        if !profiles.is_empty() {
            sources.push(SourceInfo {
                id: def.id.to_owned(),
                name: def.name.to_owned(),
                unavailable: None,
                keychain: def.keychain_service.is_some(),
                profiles,
            });
        }
    }
    sources
}

fn find_profile(browser: &str, profile: &str) -> Result<(BrowserDef, ProfilePlace)> {
    let def = browser_defs()
        .into_iter()
        .find(|d| d.id == browser)
        .context("未找到该浏览器。")?;
    if let Some(reason) = def.unavailable {
        bail!("{reason}");
    }
    ensure!(
        def.kind != SourceKind::Safari,
        "不支持直接读取 Safari Cookie。"
    );
    if def.kind == SourceKind::Chromium {
        ensure!(is_profile_folder(profile), "无效的浏览器配置名称。");
    }
    let root = root_of(&def).context("未找到该浏览器的配置目录。")?;
    let place = places(&def, &root)
        .into_iter()
        .find(|p| p.id == profile)
        .context("未找到该浏览器配置，请刷新来源列表。")?;
    Ok((def, place))
}

pub(crate) fn list_sites(browser: &str, profile: &str) -> Result<Vec<SignInSite>> {
    let (def, place) = find_profile(browser, profile)?;
    let (_, rows) = with_db_copy(&place.db, |c| meta_rows(c, def.kind))?;
    Ok(summaries(&rows))
}

fn clean_value(value: String) -> Option<String> {
    if value.len() > 16_384 || value.chars().any(|c| matches!(c, '\0' | '\r' | '\n')) {
        return None;
    }
    Some(value)
}

pub(crate) fn decrypt_chromium_value(
    encrypted: &[u8],
    plain: &str,
    host: &str,
    key: &[u8; 16],
    version: i64,
) -> Option<String> {
    if encrypted.is_empty() {
        return clean_value(plain.to_owned()).filter(|v| !v.chars().any(char::is_control));
    }
    if encrypted.len() <= 3
        || !encrypted.starts_with(b"v10")
        || !(encrypted.len() - 3).is_multiple_of(16)
    {
        return None;
    }
    let cipher = Aes128::new_from_slice(key).ok()?;
    let mut prev = [0x20u8; 16];
    let mut opened = Vec::with_capacity(encrypted.len() - 3);
    for chunk in encrypted[3..].as_chunks::<16>().0 {
        let mut block = Block::clone_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        for (byte, prev_byte) in block.iter_mut().zip(prev.iter()) {
            *byte ^= *prev_byte;
        }
        prev.copy_from_slice(chunk);
        opened.extend_from_slice(&block);
    }
    let pad = *opened.last()? as usize;
    if pad == 0 || pad > 16 || pad > opened.len() {
        return None;
    }
    if !opened[opened.len() - pad..]
        .iter()
        .all(|b| (*b as usize) == pad)
    {
        return None;
    }
    opened.truncate(opened.len() - pad);
    if version >= HOST_DIGEST_VERSION {
        if opened.len() < 32 {
            return None;
        }
        let digest = Sha256::digest(host.as_bytes());
        if opened[..32] != digest[..] {
            return None;
        }
        opened = opened[32..].to_vec();
    }
    let value = String::from_utf8(opened).ok()?;
    clean_value(value).filter(|v| !v.chars().any(char::is_control))
}

fn chromium_key_from_secret(secret: &[u8]) -> [u8; 16] {
    let mut key = [0u8; 16];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(secret, b"saltysalt", 1003, &mut key);
    key
}

#[cfg(target_os = "macos")]
fn read_keychain_secret(service: &str) -> Result<String> {
    let output = Command::new("/usr/bin/security")
        .args(["find-generic-password", "-w", "-s", service])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .context("无法运行系统 security 工具。")?;
    if !output.status.success() {
        bail!(
            "钥匙串授权被拒绝或未找到密钥（退出码 {}）。请在系统弹窗中点击“允许”后重试。",
            output.status.code().unwrap_or(-1)
        );
    }
    ensure!(output.stdout.len() <= 1024, "钥匙串密钥长度异常。");
    let secret = String::from_utf8(output.stdout)
        .context("钥匙串密钥格式不正确。")?
        .trim_end_matches(['\r', '\n'])
        .to_owned();
    ensure!(!secret.is_empty(), "钥匙串返回了空密钥。");
    Ok(secret)
}

#[cfg(not(target_os = "macos"))]
fn read_keychain_secret(_: &str) -> Result<String> {
    bail!("当前平台的 Chromium Cookie 密钥由系统钥匙串保护，不支持直接读取。")
}

pub(crate) fn read_cookies(
    browser: &str,
    profile: &str,
    sites: &[String],
) -> Result<Vec<BroughtCookie>> {
    let chosen = bringable(sites);
    ensure!(!chosen.is_empty(), "请至少选择一个可导入的网站。");
    let (def, place) = find_profile(browser, profile)?;
    let now = now_secs();
    if def.kind == SourceKind::Firefox {
        let (_, rows) = with_db_copy(&place.db, |c| meta_rows(c, def.kind))?;
        let mut out = Vec::new();
        for row in rows {
            if !in_sites(&row.meta.host, &chosen) {
                continue;
            }
            let mut cookie = row.meta;
            let Some(value) = clean_value(row.plain) else {
                continue;
            };
            cookie.value = value;
            if cookie.to_cdp(now).is_some() {
                out.push(cookie);
                if out.len() >= MAX_COOKIES {
                    break;
                }
            }
        }
        return Ok(out);
    }

    let service = def
        .keychain_service
        .context("此平台不支持直接解密 Chromium Cookie。")?;
    let (version, rows) = with_db_copy(&place.db, |c| meta_rows(c, def.kind))?;
    let matched: Vec<CookieRow> = rows
        .into_iter()
        .filter(|row| in_sites(&row.meta.host, &chosen))
        .take(MAX_COOKIES)
        .collect();
    let eligible = matched
        .iter()
        .filter(|row| row.meta.to_cdp(now).is_some())
        .count();
    if eligible == 0 {
        return Ok(Vec::new());
    }
    // Ask macOS Keychain only once, and only after we know cookies exist.
    let secret = read_keychain_secret(service)?;
    let key = chromium_key_from_secret(secret.as_bytes());
    let mut out = Vec::new();
    for row in matched {
        let CookieRow {
            meta: mut cookie,
            plain,
            encrypted,
        } = row;
        if cookie.to_cdp(now).is_none() {
            continue;
        }
        if let Some(value) = decrypt_chromium_value(&encrypted, &plain, &cookie.host, &key, version)
        {
            cookie.value = value;
            out.push(cookie);
        }
    }
    ensure!(
        !out.is_empty(),
        "所选网站的 Cookie 均无法解密，钥匙串密钥可能与该配置不匹配。"
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(
        host: &str,
        http_only: bool,
        expires: Option<f64>,
        same_site: SameSite,
    ) -> BroughtCookie {
        BroughtCookie {
            host: host.into(),
            name: "sid".into(),
            value: "token".into(),
            path: "/".into(),
            secure: true,
            http_only,
            expires,
            same_site,
            last_used: 1_700_000_000_000,
        }
    }

    #[test]
    fn site_grouping_handles_suffixes_ips_and_google() {
        assert_eq!(site_of(".Example.COM"), Some("example.com".into()));
        assert_eq!(site_of("a.b.example.co.uk"), Some("example.co.uk".into()));
        assert_eq!(site_of("foo.github.io"), Some("foo.github.io".into()));
        assert_eq!(site_of("google.com.hk"), Some("google.com.hk".into()));
        assert!(is_google_site("google.com.hk"));
        assert!(is_google_site("google.com"));
        for bad in ["localhost", "a.localhost", "127.0.0.1", ".", "com", ""] {
            assert_eq!(site_of(bad), None, "{bad}");
        }
        let sites = [
            "accounts.google.com",
            "example.org",
            "google.co.uk",
            "evil.com",
        ]
        .map(str::to_owned);
        let chosen = bringable(&sites);
        assert!(chosen.contains("example.org"));
        assert!(chosen.contains("evil.com"));
        assert!(!chosen.contains("google.com"));
        assert!(!in_sites(".accounts.google.com", &chosen));
    }

    #[test]
    fn site_lists_group_recent_held_and_google() {
        let now = 1_700_000_100.0;
        let cookies = [
            cookie(".app.example.com", true, Some(now + 3600.0), SameSite::Lax),
            cookie(".mail.com", true, Some(now + 3600.0), SameSite::Lax),
            cookie(".google.com", true, Some(now + 3600.0), SameSite::Lax),
            cookie(".visible.com", false, Some(now + 3600.0), SameSite::Lax),
        ];
        let sites = sign_in_sites(cookies.iter(), now);
        assert_eq!(sites.len(), 3);
        assert_eq!(default_picks(&sites), vec!["example.com".to_owned()]);
        assert!(sites.iter().any(|s| s.group == SiteGroup::Held));
        assert!(sites.iter().any(|s| s.group == SiteGroup::Google));
    }

    #[test]
    fn cookie_to_cdp_sets_domain_expiry_and_samesite_safely() {
        let now = 1_700_000_000.0;
        let mut c = cookie(
            ".example.com",
            true,
            Some(now + 60.0),
            SameSite::NoRestriction,
        );
        let params = c.to_cdp(now).unwrap();
        assert_eq!(params["domain"], json!(".example.com"));
        assert_eq!(params["sameSite"], json!("None"));
        assert_eq!(params["url"], json!("https://example.com/"));

        c.secure = false;
        assert!(c.to_cdp(now).unwrap().get("sameSite").is_none());
        c.expires = Some(now - 1.0);
        assert!(c.to_cdp(now).is_none());
        c.expires = None;
        c.host = "example.com".into();
        assert!(c.to_cdp(now).unwrap().get("domain").is_none());
        c.name = "bad;name".into();
        assert!(c.to_cdp(now).is_none());
    }

    #[test]
    fn chromium_v10_decrypt_verifies_padding_and_host_digest() {
        let encrypted = hex_bytes(
            "763130e21e775c22c3139575c2d03e4751ed3e94e0540757d5407ad921bf6ed5c65632244045282d5cf3e52d2bcfb7b9bb2809fa78407a9b00479e41812abc94cd330e",
        );
        let key: [u8; 16] = hex_bytes("badcd8dbba5569900adb7c530665ff51")
            .try_into()
            .unwrap();
        assert_eq!(
            decrypt_chromium_value(&encrypted, "", ".example.com", &key, 24).as_deref(),
            Some("session-token-123")
        );
        assert_eq!(
            decrypt_chromium_value(&encrypted, "", ".other.com", &key, 24),
            None
        );
        assert_eq!(
            decrypt_chromium_value(&encrypted, "", ".example.com", &key, 23),
            None // without stripping v24 digest, host hash is not the cookie value
        );
        let mut tampered = encrypted.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert_eq!(
            decrypt_chromium_value(&tampered, "", ".example.com", &key, 24),
            None
        );
        assert_eq!(
            decrypt_chromium_value(&[], "plain", "example.com", &key, 24).as_deref(),
            Some("plain")
        );
    }

    fn hex_bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn relative_profile_paths_cannot_escape_root() {
        let root = Path::new("/data/firefox");
        assert!(relative_inside(root, "Profiles/abc.default").is_some());
        assert!(relative_inside(root, "../../outside").is_none());
        assert!(relative_inside(root, "Profiles/../../outside").is_none());
    }

    #[test]
    fn firefox_copies_live_wal_without_touching_source() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("firefox");
        let profile = root.join("Profiles/abc.default");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(
            root.join("profiles.ini"),
            "[Profile0]\nName=Work\nIsRelative=1\nPath=Profiles/abc.default\nDefault=1\n",
        )
        .unwrap();
        let db_path = profile.join("cookies.sqlite");
        let source = Connection::open(&db_path).unwrap();
        source
            .execute_batch(
                "PRAGMA journal_mode = WAL;
                 PRAGMA wal_autocheckpoint = 0;
                 CREATE TABLE moz_cookies (
                     host TEXT, name TEXT, value TEXT, path TEXT, expiry INTEGER,
                     isSecure INTEGER, isHttpOnly INTEGER, sameSite INTEGER,
                     lastAccessed INTEGER, originAttributes TEXT
                 );",
            )
            .unwrap();
        let future = (now_secs() as i64 + 3600) * 1_000_000;
        source
            .execute(
                "INSERT INTO moz_cookies VALUES ('.example.org', 'sid', 'wal-token', '/', ?1, 1, 1, 1, 1700000000000000, '')",
                rusqlite::params![future],
            )
            .unwrap();
        source
            .execute(
                "INSERT INTO moz_cookies VALUES ('.container.example.org', 'cid', 'container', '/', ?1, 1, 1, 1, 1700000000000000, '^userContextId=2')",
                rusqlite::params![future],
            )
            .unwrap();
        let source_size = std::fs::metadata(&db_path).unwrap().len();

        let places = firefox_places(&root);
        assert_eq!(places.len(), 1);
        let (_, rows) = with_db_copy(&places[0].db, |c| meta_rows(c, SourceKind::Firefox)).unwrap();
        // WAL rows are visible in the copy, and container-specific cookies are excluded.
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].plain, "wal-token");
        assert_eq!(std::fs::metadata(&db_path).unwrap().len(), source_size);
        drop(source);
    }

    #[test]
    fn deletion_and_held_site_helpers_match_site_boundaries() {
        let jar = json!({"cookies": [
            {"name":"a", "domain":".example.com", "path":"/"},
            {"name":"b", "domain":"sub.example.com", "path":"/app"},
            {"name":"c", "domain":"notexample.com", "path":"/"}
        ]});
        let held = sites_with_cookies(&jar);
        assert!(held.contains("example.com") && held.contains("notexample.com"));
        assert_eq!(site_cookie_deletions(&jar, "example.com").len(), 2);
        assert!(site_cookie_deletions(&jar, "127.0.0.1").is_empty());
    }
}
