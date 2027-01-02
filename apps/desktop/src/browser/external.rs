//! Discovery and endpoint validation for an already running desktop browser.
//! Only loopback CDP WebSocket endpoints with a standard browser path are
//! accepted, and reading endpoints never touches the browser's profile data.
use super::transport::{Connection, parse_active_port, safe_ws_id};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{path::PathBuf, time::Duration};
use tokio::time::timeout;
use url::{Host, Url};

pub(crate) struct Discovered {
    pub label: String,
    pub ws_url: String,
}

pub(crate) struct ExternalTab {
    pub id: String,
    pub title: String,
    pub host: String,
}

pub(crate) struct ExternalListing {
    pub ws_url: String,
    pub label: String,
    pub tabs: Vec<ExternalTab>,
}

fn user_data_dirs() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let base = home.join("Library").join("Application Support");
        for (name, sub) in [
            ("Google Chrome", "Google/Chrome"),
            ("Google Chrome Beta", "Google/Chrome Beta"),
            ("Microsoft Edge", "Microsoft Edge"),
            ("Brave", "BraveSoftware/Brave-Browser"),
            ("Chromium", "Chromium"),
            ("Vivaldi", "Vivaldi"),
            ("Arc", "Arc/User Data"),
        ] {
            out.push((name.to_owned(), base.join(sub)));
        }
    }
    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(PathBuf::from)
                    .map(|home| home.join("AppData").join("Local"))
            });
        if let Some(base) = base {
            for (name, sub) in [
                ("Google Chrome", "Google/Chrome/User Data"),
                ("Microsoft Edge", "Microsoft/Edge/User Data"),
                ("Brave", "BraveSoftware/Brave-Browser/User Data"),
                ("Chromium", "Chromium/User Data"),
                ("Vivaldi", "Vivaldi/User Data"),
            ] {
                out.push((name.to_owned(), base.join(sub)));
            }
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .map(|h| h.join(".config"))
            });
        if let Some(base) = base {
            for (name, sub) in [
                ("Google Chrome", "google-chrome"),
                ("Google Chrome Beta", "google-chrome-beta"),
                ("Microsoft Edge", "microsoft-edge"),
                ("Brave", "BraveSoftware/Brave-Browser"),
                ("Chromium", "chromium"),
                ("Vivaldi", "vivaldi"),
            ] {
                out.push((name.to_owned(), base.join(sub)));
            }
        }
    }
    out
}

fn loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

pub(crate) fn validate_ws_url(raw: &str) -> Result<String> {
    let url = Url::parse(raw.trim()).context("远程调试地址格式不正确。")?;
    ensure!(
        url.scheme() == "ws"
            && loopback_host(&url)
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.port().is_some_and(|p| p != 0),
        "仅支持本机回环地址（127.0.0.1、localhost）的 ws:// 远程调试地址。"
    );
    let id = url
        .path()
        .strip_prefix("/devtools/browser/")
        .unwrap_or_default();
    ensure!(safe_ws_id(id), "不是有效的浏览器级 CDP 地址。");
    Ok(url.into())
}

fn port_of(ws_url: &str) -> std::option::Option<u16> {
    Url::parse(ws_url).ok()?.port()
}

pub(crate) fn discover() -> Vec<Discovered> {
    let mut found: Vec<Discovered> = Vec::new();
    for (label, dir) in user_data_dirs() {
        let path = dir.join("DevToolsActivePort");
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > 1024 {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Some(ws_url) = parse_active_port(&raw)
            && !found.iter().any(|item| item.ws_url == ws_url)
        {
            found.push(Discovered { label, ws_url });
        }
    }
    found
}

fn manual_port(input: &str) -> Result<u16> {
    let raw = input.trim();
    if let Ok(port) = raw.parse::<u16>() {
        ensure!(port != 0, "端口号需在 1–65535 之间。");
        return Ok(port);
    }
    let with_scheme = if raw.contains("://") {
        raw.to_owned()
    } else {
        format!("http://{raw}")
    };
    let url = Url::parse(&with_scheme).context("无法识别调试端口，请填写端口号或回环调试地址。")?;
    ensure!(
        matches!(url.scheme(), "http" | "ws")
            && loopback_host(&url)
            && url.username().is_empty()
            && url.password().is_none(),
        "只允许连接本机回环地址上的浏览器调试端口。"
    );
    url.port()
        .filter(|port| *port != 0)
        .context("地址中缺少有效的调试端口号。")
}

pub(crate) async fn resolve(input: &str) -> Result<String> {
    let input = input.trim();
    if input.is_empty() {
        return discover().into_iter().next().map(|d| d.ws_url).context(
            "未检测到已开启远程调试的桌面浏览器。请打开 Chrome 144+ 的 chrome://inspect/#remote-debugging 开启远程调试，或填写 127.0.0.1:端口。",
        );
    }
    if input.starts_with("ws://") {
        return validate_ws_url(input);
    }
    let port = manual_port(input)?;
    if let Some(ws_url) = discover()
        .into_iter()
        .map(|d| d.ws_url)
        .find(|ws| port_of(ws) == Some(port))
    {
        return Ok(ws_url);
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(5))
        .build()?;
    let value: Value = client
        .get(format!("http://127.0.0.1:{port}/json/version"))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .context("无法读取调试端口信息。若使用 Chrome 144+，请先开启 chrome://inspect/#remote-debugging 的远程调试开关。")?
        .json()
        .await
        .context("调试端口返回了无法识别的信息。")?;
    let ws = value["webSocketDebuggerUrl"]
        .as_str()
        .context("调试端口未提供浏览器连接地址。")?;
    let ws_url = validate_ws_url(ws)?;
    ensure!(
        port_of(&ws_url) == Some(port),
        "调试端口返回了不匹配的连接地址。"
    );
    Ok(ws_url)
}

pub(crate) async fn list_tabs(input: &str) -> Result<ExternalListing> {
    let ws_url = resolve(input).await?;
    let mut connection = Connection::open_external(&ws_url).await?;
    let result = timeout(Duration::from_secs(10), async {
        let version = connection
            .call(None, "Browser.getVersion", serde_json::json!({}))
            .await?;
        let label = version["product"]
            .as_str()
            .unwrap_or("Chromium")
            .chars()
            .filter(|c| !c.is_control())
            .take(60)
            .collect::<String>();
        let targets = connection
            .call(None, "Target.getTargets", serde_json::json!({}))
            .await?;
        let pages = targets["targetInfos"]
            .as_array()
            .context("无法读取浏览器标签列表。")?;
        let mut tabs = Vec::new();
        for page in pages {
            if page["type"] != "page" || page.get("subtype").is_some() {
                continue;
            }
            let Some(id) = page["targetId"].as_str() else {
                continue;
            };
            let raw_url = page["url"].as_str().unwrap_or("");
            let host = Url::parse(raw_url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or_else(|| {
                    if raw_url == "about:blank" || raw_url.is_empty() {
                        "空白页".to_owned()
                    } else {
                        raw_url.split(':').next().unwrap_or("内部页面").to_owned()
                    }
                });
            let title = page["title"]
                .as_str()
                .filter(|s| !s.is_empty() && *s != "about:blank")
                .unwrap_or("新标签页")
                .chars()
                .filter(|c| !c.is_control())
                .take(80)
                .collect();
            tabs.push(ExternalTab {
                id: id.to_owned(),
                title,
                host,
            });
            if tabs.len() >= 300 {
                break;
            }
        }
        Ok::<_, anyhow::Error>(ExternalListing {
            ws_url: ws_url.clone(),
            label,
            tabs,
        })
    })
    .await
    .context("读取外部标签列表超时。")?;
    connection.close().await;
    let listing = result?;
    Ok(listing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ws_urls_must_be_loopback_browser_endpoints() {
        assert!(validate_ws_url("ws://127.0.0.1:9222/devtools/browser/abc-123_DEF").is_ok());
        assert!(validate_ws_url("ws://localhost:9222/devtools/browser/abc").is_ok());
        assert!(validate_ws_url("ws://[::1]:9222/devtools/browser/abc").is_ok());
        for bad in [
            "wss://127.0.0.1:9222/devtools/browser/abc",
            "http://127.0.0.1:9222/devtools/browser/abc",
            "ws://192.168.1.10:9222/devtools/browser/abc",
            "ws://evil.example:9222/devtools/browser/abc",
            "ws://user:pass@127.0.0.1:9222/devtools/browser/abc",
            "ws://127.0.0.1:9222/devtools/page/abc",
            "ws://127.0.0.1:9222/devtools/browser/",
            "ws://127.0.0.1:9222/devtools/browser/..%2fpage",
            "ws://127.0.0.1:9222/devtools/browser/abc?x=1",
            "ws://127.0.0.1:9222/devtools/browser/abc#frag",
            "ws://127.0.0.1/devtools/browser/abc",
        ] {
            assert!(validate_ws_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn manual_ports_reject_non_loopback_and_bad_ports() {
        assert_eq!(manual_port("9222").unwrap(), 9222);
        assert_eq!(manual_port("127.0.0.1:9333").unwrap(), 9333);
        assert_eq!(manual_port("http://localhost:9444/json").unwrap(), 9444);
        assert_eq!(manual_port("[::1]:9555").unwrap(), 9555);
        for bad in [
            "0",
            "70000",
            "10.0.0.5:9222",
            "example.org:9222",
            "http://127.0.0.1",
            "ws://127.0.0.1",
        ] {
            assert!(manual_port(bad).is_err(), "{bad}");
        }
    }
}
