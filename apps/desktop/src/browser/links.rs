use super::*;
use crate::experience::LinkTarget;
use std::collections::HashSet;
use url::{Host, Url};

#[derive(Default)]
pub(super) struct Links {
    seen: HashSet<String>,
    pending: Option<Url>,
    pub(super) navigate: Option<String>,
}

pub(crate) fn reply_url(raw: &str) -> Option<Url> {
    // Unlike the address bar, a reply must supply an absolute web URL.
    let (scheme, _) = raw.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        || raw.chars().any(char::is_control)
    {
        return None;
    }
    Url::parse(&engine::address(raw).ok()?).ok()
}

fn local(url: &Url) -> bool {
    let local_v4 = |ip: std::net::Ipv4Addr| {
        ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
    };
    match url.host() {
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            !name.contains('.') || name.ends_with(".localhost") || name.ends_with(".local")
        }
        Some(Host::Ipv4(ip)) => local_v4(ip),
        Some(Host::Ipv6(ip)) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.to_ipv4_mapped().is_some_and(local_v4)
        }
        None => true,
    }
}

impl Links {
    fn target(&self, url: &Url, options: experience::Experience, alternate: bool) -> LinkTarget {
        if options.link_target == LinkTarget::Ask
            || (options.confirm_links && !self.seen.contains(&url.origin().ascii_serialization()))
        {
            LinkTarget::Ask
        } else if local(url) || (options.link_target == LinkTarget::Session) != alternate {
            LinkTarget::Session
        } else {
            LinkTarget::System
        }
    }
}

fn open_system(url: &Url) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let mut opener = std::process::Command::new("open");
    #[cfg(windows)]
    let mut opener = {
        let mut command = std::process::Command::new("rundll32.exe");
        command.arg("url.dll,FileProtocolHandler");
        command
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    let mut opener = std::process::Command::new("xdg-open");
    let mut child = opener.arg(url.as_str()).spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

impl Desktop {
    pub(crate) fn follow_reply_link(&mut self, ui: &mut Ui<'_>, url: Url) {
        let target = self
            .browser
            .links
            .target(&url, self.experience(), ui.input().command);
        if target == LinkTarget::Ask {
            self.browser.links.pending = Some(url);
            ui.open_dialog(("reply-link", self.pane));
        } else {
            self.open_reply_link(url, target);
        }
    }

    fn open_reply_link(&mut self, url: Url, target: LinkTarget) {
        if target == LinkTarget::System && !local(&url) {
            if let Err(error) = open_system(&url) {
                self.error = format!("无法打开系统浏览器：{error}");
                return;
            }
        } else {
            self.browser.links.navigate = Some(url.to_string());
            self.open_browser_tab();
        }
        self.browser
            .links
            .seen
            .insert(url.origin().ascii_serialization());
    }

    pub(crate) fn reply_link_dialog(&mut self, ui: &mut Ui<'_>) {
        let key = ("reply-link", self.pane);
        let Some(url) = &self.browser.links.pending else {
            return;
        };
        let mut choice = None;
        ui.dialog(key).title("打开链接？").children(|ui| {
            ui.text(url.origin().ascii_serialization())
                .font_medium()
                .w_fill();
            ui.scroll().w_fill().max_h(160.).children(|ui| {
                ui.text(url.as_str())
                    .w_fill()
                    .selectable()
                    .text_sm()
                    .muted();
            });
            ui.row().w_fill().gap(8.).justify_end().children(|ui| {
                if ui.button("取消").ghost().clicked() {
                    ui.close_dialog(key);
                }
                if !local(url) && ui.button("系统浏览器").outline().clicked() {
                    choice = Some(LinkTarget::System);
                }
                if ui.button("会话浏览器").primary().clicked() {
                    choice = Some(LinkTarget::Session);
                }
            });
        });
        if let Some(target) = choice {
            ui.close_dialog(key);
            let url = self.browser.links.pending.take().unwrap();
            self.open_reply_link(url, target);
        } else if ui.dialog_dismissed(key) || !ui.is_dialog_open(key) {
            self.browser.links.pending = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_absolute_http_links_without_credentials_are_interactive() {
        for raw in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "/relative",
            "https://a:b@example.com",
            "https://example.org/\n",
        ] {
            assert!(reply_url(raw).is_none(), "{raw}");
        }
        assert!(reply_url("https://example.org/path?q=1#here").is_some());
    }

    #[test]
    fn local_links_stay_in_session_even_with_modifier() {
        let options = experience::Experience {
            confirm_links: false,
            ..Default::default()
        };
        for host in [
            "localhost",
            "dev.localhost.",
            "127.1",
            "[::1]",
            "[::ffff:127.0.0.1]",
            "192.168.1.1",
            "10.0.0.1",
        ] {
            let url = reply_url(&format!("http://{host}:8000")).unwrap();
            for alternate in [true, false] {
                assert_eq!(
                    Links::default().target(&url, options, alternate),
                    LinkTarget::Session
                );
            }
        }
    }

    #[test]
    fn confirmation_is_scoped_to_origin_and_clear_resets_it() {
        let mut browser = Browser::default();
        let mut options = experience::Experience::default();
        let url = reply_url("https://example.org/one").unwrap();
        assert_eq!(browser.links.target(&url, options, false), LinkTarget::Ask);
        browser
            .links
            .seen
            .insert(url.origin().ascii_serialization());
        let next = reply_url("https://example.org/two").unwrap();
        assert_eq!(
            browser.links.target(&next, options, false),
            LinkTarget::System
        );
        assert_eq!(
            browser.links.target(&next, options, true),
            LinkTarget::Session
        );
        let changed = reply_url("https://example.org:8080").unwrap();
        assert_eq!(
            browser.links.target(&changed, options, false),
            LinkTarget::Ask
        );
        options.link_target = LinkTarget::Ask;
        assert_eq!(browser.links.target(&next, options, true), LinkTarget::Ask);
        options.link_target = LinkTarget::Session;
        assert_eq!(
            browser.links.target(&next, options, true),
            LinkTarget::System
        );
        browser.clear_data();
        assert_eq!(browser.links.target(&next, options, false), LinkTarget::Ask);
    }
}
