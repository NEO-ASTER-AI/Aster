use super::*;
use std::io::Write;

fn fixture(code: &str) -> Package {
    Package::from_envelope(Envelope {
        abi: 1,
        id: "fixture".into(),
        version: 1,
        name: "Guest".into(),
        description: "fixture".into(),
        wasm: STANDARD.encode(wat::parse_str(code).unwrap()),
    })
    .unwrap()
}

#[test]
fn example_keeps_utf8_and_runs_in_a_clean_instance() {
    let package = Package::example();
    assert_eq!(
        package.run("中文\nA & B\n\n").unwrap(),
        "> 中文\n> A & B\n> \n"
    );
    assert_eq!(package.run("A").unwrap(), "> A");
    assert_eq!(package.run("").unwrap(), "");
    assert_eq!(
        package.run(&"\n".repeat(MAX_INPUT)).unwrap().len(),
        MAX_OUTPUT
    );
    assert!(package.run(&"x".repeat(MAX_INPUT + 1)).is_err());
}

#[test]
fn installers_check_layout_versions_and_stale_selection() {
    let temp = tempfile::tempdir().unwrap();
    let registry = Registry::new(temp.path().join("filters"));
    let package = Package::example();
    let mut path = tempfile::NamedTempFile::new_in(temp.path()).unwrap();
    path.write_all(&package.encode()).unwrap();
    let incoming = Package::inspect(path.path()).unwrap();
    let one = incoming.entry();
    assert_eq!(one, package.entry());
    assert!(registry.list().unwrap().is_empty());
    registry.install(&incoming, None).unwrap();
    assert_eq!(
        registry.list().unwrap().as_slice(),
        std::slice::from_ref(one)
    );
    assert!(registry.install(&incoming, None).is_err());
    assert!(registry.install(&incoming, Some(one)).is_err());
    let mut env: Envelope = serde_json::from_slice(&package.encode()).unwrap();
    env.version = 2;
    let upgrade = Package::from_envelope(env).unwrap();
    registry.install(&upgrade, Some(one)).unwrap();
    assert!(registry.run(one, "old").is_err());
    assert!(registry.remove(one).is_err());
    assert_eq!(registry.run(upgrade.entry(), "ok").unwrap(), "> ok");
    registry.remove(upgrade.entry()).unwrap();
    assert!(registry.list().unwrap().is_empty());
}

#[test]
fn installation_checks_abi_before_any_guest_call() {
    let folder = tempfile::tempdir().unwrap();
    let registry = Registry::new(folder.path().into());
    for module in [
        r#"(module (import "host" "noop" (func)))"#,
        r#"(module (func $start unreachable) (start $start))"#,
        r#"(module (memory (export "memory") 160))"#,
        r#"(module (memory (export "memory") 1) (func (export "alloc"))) "#,
    ] {
        assert!(registry.install(&fixture(module), None).is_err());
        assert!(registry.list().unwrap().is_empty());
    }
    let sample = Package::example();
    for id in [".", "../escape", "C:", "/tmp/evil", "a/B", "x\\y", ""] {
        let mut bad: Envelope = serde_json::from_slice(&sample.encode()).unwrap();
        bad.id = id.into();
        assert!(Package::from_envelope(bad).is_err());
    }
}

#[test]
fn invalid_guest_regions_growth_and_infinite_loops_fail_closed() {
    let module = |body: &str| {
        fixture(&format!(
            r#"(module
      (memory (export "memory") 1)
      (func (export "alloc") (param i32) (result i32) i32.const 0)
      (func (export "run") (param i32 i32) (result i64) {body}))"#
        ))
    };
    for body in [
        "i64.const 0xffffffff00000010",
        "i64.const 999999999",
        "(drop (memory.grow (i32.const 256))) i64.const 0",
        "unreachable",
        "(loop $forever (br $forever)) i64.const 0",
    ] {
        assert!(module(body).run("hello").is_err());
    }
}
