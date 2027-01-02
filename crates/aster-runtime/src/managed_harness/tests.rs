use super::*;
use crate::{Discovery, Protocol, discovery::scan_directories};
use std::{
    os::unix::fs::{PermissionsExt, symlink},
    sync::Arc,
    time::{Duration, Instant},
};

/// The fixture accepts only our exact local contract. It never contacts npm,
/// writes to the user's profile, or invokes any installed Node.js.
const NODE: &str = r#"#!/usr/bin/python3
import json,os,pathlib,sys,time
root=pathlib.Path(__file__).parent
args=sys.argv[1:]
assert os.path.samefile(os.environ["HOME"], os.getcwd())
assert "ASTER_TOKEN" not in os.environ and "NPM_TOKEN" not in os.environ
assert "NODE_OPTIONS" not in os.environ and "NPM_CONFIG_REGISTRY" not in os.environ
assert os.environ["PATH"] == str(root)
if args[0]=="--check":
    assert pathlib.Path(args[1]).is_file()
    sys.exit(0)
if args[-1]=="--version":
    print(pathlib.Path(args[0]).read_text())
    sys.exit(0)
assert args[0]==str(root/"node_modules/npm/bin/npm-cli.js")
for flag in ["--ignore-scripts","--registry=https://registry.npmjs.org/","--strict-ssl","--no-audit","--no-fund"]:
    assert flag in args
for flag in ["--userconfig","--globalconfig"]:
    assert pathlib.Path(args[args.index(flag)+1]).read_text()==""
mode=(root/"mode").read_text()
if mode=="bad":
    print(json.dumps({"error":{"code":"EBADENGINE","summary":"never-display-sensitive-output"}}))
    sys.exit(1)
if "view" in args:
    assert args[-2].endswith("@latest")
    print(json.dumps((root/"version").read_text()))
    sys.exit(0)
assert args[-2]=="install" and "--global=false" in args and "--no-save" in args
assert "--engine-strict" in args and "--include=optional" in args
name,ver=args[-1].rsplit("@",1)
assert not ver=="latest"
commands={"@openai/codex":"codex","@google/gemini-cli":"gemini","@agentclientprotocol/codex-acp":"codex-acp","@earendil-works/pi-coding-agent":"pi","@agentclientprotocol/claude-agent-acp":"claude-agent-acp"}
target=pathlib.Path(args[args.index("--prefix")+1])/"node_modules"/name
target.mkdir(parents=True)
(root/"called").write_text(args[-1])
if mode=="slow":
    time.sleep(25)
if mode=="missing":
    sys.exit(0)
data={"name":name,"version":ver,"bin":{commands[name]:"entry.js"}}
if mode=="wrong":
    data["name"]="unknown"
if mode=="escape":
    data["bin"][commands[name]]="../../../outside.js"
(target/"package.json").write_text(json.dumps(data))
(target/"entry.js").write_text("9.9.9" if mode=="mismatch" else ver)
if mode=="link":
    (target/"entry.js").unlink()
    (target/"entry.js").symlink_to(root/"outside.js")
"#;

fn script(path: &Path, body: &str) {
    // Write beside the target and rename into place: a concurrently forked
    // child can inherit the write handle of a directly written file and make
    // the next exec fail with ETXTBSY while other tests run in parallel.
    let staging = path.with_extension("staging");
    fs::write(&staging, body).unwrap();
    fs::set_permissions(&staging, fs::Permissions::from_mode(0o700)).unwrap();
    fs::rename(&staging, path).unwrap();
}

struct Fixture {
    temp: tempfile::TempDir,
    tools: Tools,
    root: ManagedHarnesses,
}

impl Fixture {
    fn new() -> Self {
        // macOS may expose /private/var through the /var symlink in TMPDIR.
        let parent = std::env::temp_dir().canonicalize().unwrap();
        let temp = tempfile::tempdir_in(parent).unwrap();
        let bin = temp.path();
        script(&bin.join("node"), NODE);
        fs::create_dir_all(bin.join("node_modules/npm/bin")).unwrap();
        fs::write(bin.join("node_modules/npm/bin/npm-cli.js"), "").unwrap();
        fs::write(bin.join("mode"), "ok").unwrap();
        fs::write(bin.join("version"), "1.2.3").unwrap();
        fs::write(bin.join("outside.js"), "1.2.3").unwrap();
        let tools = Tools::locate(&[bin.to_path_buf()]).unwrap();
        let root = ManagedHarnesses::new(bin.join("harnesses"));
        Self { temp, tools, root }
    }

    fn check(&self, id: &str) -> Result<Offer> {
        self.root.check_with(
            Package::for_id(id).unwrap(),
            &Control::default(),
            self.tools.clone(),
        )
    }

    fn scan(&self, ids: &[&str]) -> crate::DiscoveryScan {
        let config = Discovery {
            cwd: self.temp.path().to_path_buf(),
            agents: ids.iter().map(|name| name.to_string()).collect(),
        };
        scan_directories(
            &config,
            std::slice::from_ref(&config.cwd),
            Some(&ManagedHarnesses::new(self.root.root.clone())),
        )
        .unwrap()
    }
}

#[test]
fn checks_are_read_only_and_install_the_reviewed_version_for_both_codex_adapters() {
    let fx = Fixture::new();
    let bin = fx.temp.path();
    script(&bin.join("codex"), "#!/bin/sh\necho 0.1.0\n");
    let offer = fx.check("codex-app").unwrap();
    assert_eq!(offer.package(), Package::for_id("codex-cli").unwrap());
    assert!(offer.current_at_least("codex-cli 1.2.3"));
    assert!(!offer.current_at_least("1.2.2"));
    assert!(!offer.current_at_least("unknown"));
    assert!(!fx.root.root.exists());
    assert!(!bin.join("called").exists());
    fs::write(bin.join("version"), "2.0.0").unwrap();
    let control = Control::default();
    fx.root
        .install(&offer, &control, || {
            assert!(!control.cancel(), "activation is indivisible");
            Ok(())
        })
        .unwrap();
    assert_eq!(
        fs::read_to_string(bin.join("called")).unwrap(),
        "@openai/codex@1.2.3"
    );
    assert_eq!(
        fs::read_to_string(bin.join("codex")).unwrap(),
        "#!/bin/sh\necho 0.1.0\n"
    );
    let copies = fx.scan(&["codex-app", "codex-cli"]);
    assert_eq!(copies.agents["codex-app"].program, fx.tools.node);
    assert_eq!(
        copies.agents["codex-app"].args[0],
        copies.agents["codex-cli"].args[0]
    );
    assert_eq!(copies.agents["codex-app"].args[1], "app-server");
    assert_eq!(copies.agents["codex-cli"].args[1], "exec");
    assert_eq!(copies.agents["codex-cli"].protocol, Protocol::Codex);
    assert!(
        copies
            .harnesses
            .iter()
            .filter(|h| h.command == "codex")
            .all(|h| h.version == "1.2.3" && h.path.starts_with(fx.root.root.to_str().unwrap()))
    );
    assert!(
        fx.root
            .install(&offer, &Control::default(), || Ok(()))
            .is_err(),
        "stale offer"
    );
    let second = fx.check("codex-cli").unwrap();
    fx.root
        .install(&second, &Control::default(), || Ok(()))
        .unwrap();
    let next = fx.scan(&["codex-app", "codex-cli"]);
    assert_ne!(
        next.agents["codex-cli"].args[0],
        copies.agents["codex-cli"].args[0]
    );
    assert!(
        Path::new(&copies.agents["codex-cli"].args[0]).exists(),
        "running tasks keep old files"
    );
    let reset = fx.root.choose(second.package(), None).unwrap();
    fx.root
        .apply_choice(&reset, &Control::default(), || Ok(()))
        .unwrap();
    assert_eq!(
        fx.scan(&["codex-cli"]).agents["codex-cli"].program,
        bin.join("codex")
    );
}

#[test]
fn only_allowlisted_packages_and_stable_versions_are_accepted() {
    let fx = Fixture::new();
    assert!(Package::for_id("@openai/codex").is_none());
    assert!(Package::for_id("pi;echo").is_none());
    assert!(Tools::locate(&[]).is_err());
    for h in crate::HARNESSES {
        assert!(Package::for_id(h.id).is_some());
    }
    for version in [
        "latest",
        "1.2.3;echo",
        "1.2.3-beta",
        "1.2.3+dev",
        "../escape",
    ] {
        fs::write(fx.temp.path().join("version"), version).unwrap();
        assert!(fx.check("pi").is_err());
    }
    fs::write(fx.temp.path().join("mode"), "bad").unwrap();
    let error = fx.check("pi").unwrap_err().to_string();
    assert!(error.contains("版本不兼容"));
    assert!(!error.contains("never-display"));
}

#[test]
fn acp_and_pi_launchers_retain_protocol_arguments() {
    let fx = Fixture::new();
    let ids = ["gemini", "pi", "claude", "codex"];
    for id in ids {
        let offer = fx.check(id).unwrap();
        fx.root
            .install(&offer, &Control::default(), || Ok(()))
            .unwrap();
    }
    let scan = fx.scan(&ids);
    assert_eq!(&scan.agents["gemini"].args[1..], ["--acp"]);
    assert_eq!(&scan.agents["pi"].args[1..], ["--mode", "rpc"]);
    assert!(scan.agents["pi"].resume);
    assert!(scan.agents["claude"].args[0].contains("claude-agent-acp"));
    assert_eq!(scan.agents["codex"].protocol, Protocol::Acp);
    assert_eq!(scan.agents.len(), 4);
}

#[test]
fn failed_update_bad_manifest_and_scan_failure_keep_current_copy() {
    let fx = Fixture::new();
    let initial = fx.check("pi").unwrap();
    fx.root
        .install(&initial, &Control::default(), || Ok(()))
        .unwrap();
    let previous = fx.scan(&["pi"]).agents["pi"].args.clone();
    fs::write(fx.temp.path().join("version"), "1.2.4").unwrap();
    let offer = fx.check("pi").unwrap();
    for mode in ["bad", "missing", "wrong", "escape", "link", "mismatch"] {
        fs::write(fx.temp.path().join("mode"), mode).unwrap();
        assert!(
            fx.root
                .install(&offer, &Control::default(), || panic!(
                    "bad install must not rescan"
                ))
                .is_err()
        );
        assert_eq!(fx.scan(&["pi"]).agents["pi"].args, previous);
    }
    fs::write(fx.temp.path().join("mode"), "ok").unwrap();
    let mut calls = 0;
    let failed = fx.root.install(&offer, &Control::default(), || {
        calls += 1;
        if calls == 1 {
            bail!("scan failed");
        }
        Ok(())
    });
    assert!(failed.is_err());
    assert_eq!(calls, 2);
    assert_eq!(fx.scan(&["pi"]).agents["pi"].args, previous);
    let count = fs::read_dir(fx.root.directory(offer.package()))
        .unwrap()
        .flatten()
        .filter(|f| f.file_name().to_string_lossy().starts_with("release-"))
        .count();
    assert_eq!(count, 1);
}

#[test]
fn cancellation_cleans_staging_and_releases_install_lock() {
    let fx = Fixture::new();
    let offer = fx.check("pi").unwrap();
    fs::write(fx.temp.path().join("mode"), "slow").unwrap();
    let control = Arc::new(Control::default());
    std::thread::scope(|scope| {
        let job = scope.spawn(|| {
            fx.root
                .install(&offer, &control, || panic!("must not switch"))
        });
        let start = Instant::now();
        while !fx.temp.path().join("called").exists() {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(control.phase(), Phase::Downloading);
        assert!(
            fx.root
                .install(&offer, &Control::default(), || Ok(()))
                .is_err()
        );
        assert!(control.cancel());
        assert!(job.join().unwrap().is_err());
        assert!(start.elapsed() < Duration::from_secs(6));
    });
    assert_eq!(fx.root.source(offer.package()).unwrap(), Source::System);
    fs::write(fx.temp.path().join("mode"), "ok").unwrap();
    fx.root
        .install(&offer, &Control::default(), || Ok(()))
        .unwrap();
    assert_eq!(fx.root.source(offer.package()).unwrap(), Source::Private);
}

#[test]
fn local_choice_requires_expected_executable_and_never_silently_falls_back() {
    let fx = Fixture::new();
    let package = Package::for_id("pi").unwrap();
    let dir = fx.temp.path().join("custom");
    fs::create_dir(&dir).unwrap();
    let custom = dir.join("pi");
    let system = fx.temp.path().join("pi");
    script(&system, "#!/bin/sh\necho 1.0.0\n");
    script(&dir.join("other"), "#!/bin/sh\necho bad\n");
    assert!(fx.root.choose(package, Some(dir.join("other"))).is_err());
    assert!(fx.root.choose(package, Some("pi".into())).is_err());
    symlink(dir.join("other"), &custom).unwrap();
    assert!(fx.root.choose(package, Some(custom.clone())).is_err());
    fs::remove_file(&custom).unwrap();
    let marker = dir.join("called");
    script(
        &custom,
        &format!("#!/bin/sh\ntouch '{}'; echo 2.0.0\n", marker.display()),
    );
    let choice = fx.root.choose(package, Some(custom.clone())).unwrap();
    assert_eq!(choice.package(), package);
    assert!(
        !marker.exists(),
        "preview must not execute unconfirmed program"
    );
    assert_eq!(choice.target(), Some(custom.as_path()));
    fs::write(&custom, "#!/bin/sh\necho 3.0.0\n").unwrap();
    assert!(
        fx.root
            .apply_choice(&choice, &Control::default(), || Ok(()))
            .is_err()
    );
    let choice = fx.root.choose(package, Some(custom.clone())).unwrap();
    fx.root
        .apply_choice(&choice, &Control::default(), || Ok(()))
        .unwrap();
    let scan = fx.scan(&["pi"]);
    assert_eq!(scan.agents["pi"].program, custom);
    assert_eq!(
        scan.harnesses
            .iter()
            .find(|h| h.id == "pi")
            .unwrap()
            .version,
        "3.0.0"
    );
    fs::remove_file(custom).unwrap();
    assert!(fx.scan(&["pi"]).agents.is_empty());
    let reset = fx.root.choose(package, None).unwrap();
    fx.root
        .apply_choice(&reset, &Control::default(), || Ok(()))
        .unwrap();
    assert_eq!(fx.scan(&["pi"]).agents["pi"].program, system);
}
