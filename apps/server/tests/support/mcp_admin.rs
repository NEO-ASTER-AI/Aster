use super::*;
use aster_protocol::{ExtensionAction as Op, McpEndpointInput, Role, SecretString};
use serde_json::json;
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

const MCP_PEER: &str = include_str!("../../../../tests/mcp.py");
const HOME_PEER: &str = r#"
import json,os,sys
assert "ASTER_TOKEN" not in os.environ
home=os.environ.get("HOME","")
assert os.path.isabs(home) and "mcp-homes" in home, home
assert os.environ.get("npm_config_cache")==os.path.join(home,"npm-cache"), os.environ.get("npm_config_cache")
assert os.path.exists(os.environ["npm_config_cache"])
assert os.getcwd()==os.path.join(os.path.dirname(home),"work"), os.getcwd()
for line in sys.stdin:
    m=json.loads(line)
    if m["method"]=="initialize":
        print(json.dumps({"jsonrpc":"2.0","id":m["id"],"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"home","version":"1"}}}),flush=True)
    elif m["method"]=="tools/list":
        print(json.dumps({"jsonrpc":"2.0","id":m["id"],"result":{"tools":[{"name":"check","description":"check","inputSchema":{"type":"object","properties":{}}}]}}),flush=True)
"#;

fn ext(action: Op) -> Call {
    Call::Extension { action }
}

fn add(name: &str, endpoint: McpEndpointInput, secret: Option<&str>) -> Call {
    ext(Op::AddServer {
        name: name.into(),
        endpoint,
        secret: secret.map(SecretString::new),
    })
}

fn remove(name: &str) -> Call {
    ext(Op::RemoveServer { name: name.into() })
}

async fn fixture() -> Server {
    Server::start_with(|dir, source| {
        std::fs::write(dir.join("mcp.py"), MCP_PEER).unwrap();
        source.push_str(&format!(
            r#"
[mcp.static_peer]
program="/usr/bin/python3"
args=["mcp.py"]
cwd="{}"
"#,
            dir.display()
        ));
    })
    .await
}

fn token_path(server: &Server, name: &str) -> PathBuf {
    server.dir.path().join("mcp-tokens").join(format!(
        "{}.token",
        aster_runtime::gateway::sha256_hex(name.as_bytes())
    ))
}

fn home_path(server: &Server, name: &str) -> PathBuf {
    server
        .dir
        .path()
        .join("mcp-homes")
        .join(aster_runtime::gateway::sha256_hex(name.as_bytes()))
}

fn directory_names(path: &Path) -> Vec<std::ffi::OsString> {
    std::fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect()
}

#[tokio::test]
async fn admin_add_stdio_discovers_tools_and_invokes_through_approval() {
    let server = fixture().await;
    let admin = server.host();
    let script = server.dir.path().join("mcp.py");
    let request = add(
        "ui_stdio",
        McpEndpointInput::Stdio {
            command: format!("/usr/bin/python3 \"{}\"", script.display()),
        },
        None,
    );
    assert!(Role::Admin.permits(&request));
    for role in [
        Role::Viewer,
        Role::Operator,
        Role::Reviewer,
        Role::Maintainer,
    ] {
        assert!(!role.permits(&request), "{}", role.name());
        assert!(!role.permits(&remove("ui_stdio")), "{}", role.name());
    }

    let Reply::Services(items) = admin.call(request).await.unwrap() else {
        panic!()
    };
    let added = items
        .iter()
        .find(|service| service.name == "ui_stdio")
        .expect("added service is described");
    assert_eq!(added.transport, "stdio");
    assert_eq!(added.protocol, "2025-11-25");
    assert!(!added.authenticated);
    assert_eq!(added.origin, "stdio");
    assert!(items.iter().any(|service| service.name == "static_peer"));

    let root = home_path(&server, "ui_stdio");
    for path in [
        root.clone(),
        root.join("work"),
        root.join("home"),
        root.join("home/npm-cache"),
    ] {
        let metadata = std::fs::symlink_metadata(&path).unwrap();
        assert!(metadata.is_dir(), "{path:?}");
        assert_eq!(
            metadata.permissions().mode() & 0o077,
            0,
            "{path:?} must be private"
        );
    }

    let Reply::Tools(tools) = admin
        .call(ext(Op::Tools {
            server: "ui_stdio".into(),
        }))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(tools.iter().any(|tool| tool.name == "echo"), "{tools:?}");

    let sid = server.session("text").await;
    let Reply::Approval(approval) = admin
        .call(ext(Op::Invoke {
            server: "ui_stdio".into(),
            tool: "echo".into(),
            arguments: json!({"message": "hello"}),
            session: sid,
        }))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(approval.kind, "mcp");
    assert_eq!(approval.state, "pending");
    assert!(
        !root.join("work/calls").exists(),
        "unapproved tool calls must not execute"
    );
}

#[tokio::test]
async fn stdio_uses_private_home_and_never_a_shell() {
    let server = fixture().await;
    let admin = server.host();
    let script = server.dir.path().join("home_peer.py");
    std::fs::write(&script, HOME_PEER).unwrap();
    let command = format!("python3 \"{}\" && touch pwned", script.display());
    let Reply::Services(items) = admin
        .call(add("ui_home", McpEndpointInput::Stdio { command }, None))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(items.iter().any(|service| service.name == "ui_home"));
    let Reply::Tools(tools) = admin
        .call(ext(Op::Tools {
            server: "ui_home".into(),
        }))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(tools.iter().any(|tool| tool.name == "check"));
    let root = home_path(&server, "ui_home");
    assert!(
        !root.join("work/pwned").exists(),
        "stdio commands must not be interpreted by a shell"
    );
    assert!(!server.dir.path().join("pwned").exists());
}

#[tokio::test]
async fn http_secret_is_private_and_invalid_endpoints_are_rejected() {
    let mut server = fixture().await;
    let admin = server.host();
    let secret = "fixture_secret_value_123";
    let url = "http://127.0.0.1:9/mcp";
    let Reply::Services(items) = admin
        .call(add(
            "ui_http",
            McpEndpointInput::Http { url: url.into() },
            Some(secret),
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    let service = items
        .iter()
        .find(|service| service.name == "ui_http")
        .unwrap();
    assert_eq!(service.transport, "http");
    assert_eq!(service.origin, "http://127.0.0.1:9");
    assert!(service.authenticated);
    let reply_json = serde_json::to_string(&Reply::Services(items)).unwrap();
    assert!(!reply_json.contains(secret));
    assert!(!reply_json.contains("mcp-tokens"));
    assert!(!reply_json.contains(".token"));

    let token = token_path(&server, "ui_http");
    assert_eq!(std::fs::read_to_string(&token).unwrap(), secret);
    let metadata = std::fs::symlink_metadata(&token).unwrap();
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    let token_dir = server.dir.path().join("mcp-tokens");
    assert_eq!(
        std::fs::symlink_metadata(&token_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o077,
        0
    );

    let Reply::Audit(entries) = admin.call(Call::Audit).await.unwrap() else {
        panic!()
    };
    assert!(
        entries
            .iter()
            .any(|entry| entry.action == "mcp_added" && entry.target == "ui_http")
    );
    let audit_json = serde_json::to_string(&entries).unwrap();
    assert!(!audit_json.contains(secret));

    for suffix in ["runtime.sqlite", "runtime.sqlite-wal"] {
        if let Ok(bytes) = std::fs::read(server.dir.path().join(suffix)) {
            assert!(
                !bytes
                    .windows(secret.len())
                    .any(|window| window == secret.as_bytes()),
                "database bytes must not contain the bearer secret ({suffix})"
            );
        }
    }

    let tokens_before = directory_names(&token_dir);
    for (index, invalid) in [
        "http://example.org/mcp",
        "https://example.org/mcp?token=dummy",
        "https://example.org/mcp#fragment",
        "file:///tmp/mcp",
        "http://localhost/mcp",
    ]
    .iter()
    .enumerate()
    {
        assert!(
            admin
                .call(add(
                    &format!("bad_{index}"),
                    McpEndpointInput::Http {
                        url: (*invalid).into()
                    },
                    Some(secret),
                ))
                .await
                .is_err(),
            "{invalid}"
        );
    }
    assert_eq!(directory_names(&token_dir), tokens_before);

    let script = server.dir.path().join("mcp.py");
    assert!(
        admin
            .call(add(
                "ui_secret_stdio",
                McpEndpointInput::Stdio {
                    command: format!("/usr/bin/python3 {}", script.display()),
                },
                Some(secret),
            ))
            .await
            .is_err(),
        "stdio servers must reject interface secrets"
    );

    assert!(
        admin
            .call(add(
                "ui_http",
                McpEndpointInput::Http {
                    url: "http://127.0.0.1:10/mcp".into(),
                },
                Some("other_secret_456"),
            ))
            .await
            .is_err(),
        "duplicate names must not overwrite"
    );
    assert_eq!(std::fs::read_to_string(&token).unwrap(), secret);
    for name in ["", " pad", "pad ", &"x".repeat(129)] {
        assert!(
            admin
                .call(add(name, McpEndpointInput::Http { url: url.into() }, None,))
                .await
                .is_err(),
            "{name:?}"
        );
    }

    server.process.kill().unwrap();
    server.process.wait().unwrap();
    let store = aster_storage::Store::open(&server.dir.path().join("runtime.sqlite")).unwrap();
    let rows = store.mcp_servers().await.unwrap();
    let row = rows
        .iter()
        .find(|row| row.name == "ui_http")
        .expect("persisted row");
    assert!(row.spec.contains("bearer_file"), "{}", row.spec);
    assert!(row.spec.contains(token.to_str().unwrap()), "{}", row.spec);
    assert!(!row.spec.contains(secret), "{}", row.spec);
}

#[tokio::test]
async fn static_servers_are_protected_and_removal_cleans_dynamic_state() {
    let server = fixture().await;
    let admin = server.host();
    assert!(
        admin
            .call(add(
                "static_peer",
                McpEndpointInput::Http {
                    url: "https://example.org/mcp".into()
                },
                None,
            ))
            .await
            .is_err(),
        "static configured names cannot be overwritten"
    );
    assert!(
        admin.call(remove("static_peer")).await.is_err(),
        "static configured servers cannot be removed from the UI"
    );

    let script = server.dir.path().join("mcp.py");
    let command = format!("/usr/bin/python3 {}", script.display());
    let Reply::Services(items) = admin
        .call(add(
            "ui_dyn",
            McpEndpointInput::Stdio {
                command: command.clone(),
            },
            None,
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(items.iter().any(|service| service.name == "ui_dyn"));
    let Reply::Tools(tools) = admin
        .call(ext(Op::Tools {
            server: "ui_dyn".into(),
        }))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(tools.iter().any(|tool| tool.name == "echo"));
    let root = home_path(&server, "ui_dyn");
    assert!(root.is_dir());

    let Reply::Services(items) = admin.call(remove("ui_dyn")).await.unwrap() else {
        panic!()
    };
    assert!(!items.iter().any(|service| service.name == "ui_dyn"));
    assert!(items.iter().any(|service| service.name == "static_peer"));
    assert!(!root.exists(), "private home must be removed");
    assert!(
        admin
            .call(ext(Op::Tools {
                server: "ui_dyn".into()
            }))
            .await
            .is_err(),
        "removed servers are unknown"
    );

    let Reply::Services(items) = admin.call(remove("ui_dyn")).await.unwrap() else {
        panic!()
    };
    assert!(!items.iter().any(|service| service.name == "ui_dyn"));
    let Reply::Audit(entries) = admin.call(Call::Audit).await.unwrap() else {
        panic!()
    };
    assert!(
        entries
            .iter()
            .any(|entry| entry.action == "mcp_removed" && entry.target == "ui_dyn")
    );

    admin
        .call(add("ui_dyn", McpEndpointInput::Stdio { command }, None))
        .await
        .unwrap();
    let Reply::Services(items) = admin.call(remove("ui_dyn")).await.unwrap() else {
        panic!()
    };
    assert!(!items.iter().any(|service| service.name == "ui_dyn"));
}

#[tokio::test]
async fn dynamic_servers_survive_restart_and_removal_persists() {
    let mut server = fixture().await;
    let secret = "persisted_secret_123";
    server
        .host()
        .call(add(
            "ui_persist_http",
            McpEndpointInput::Http {
                url: "https://example.org/mcp".into(),
            },
            Some(secret),
        ))
        .await
        .unwrap();
    let script = server.dir.path().join("mcp.py");
    server
        .host()
        .call(add(
            "ui_persist_stdio",
            McpEndpointInput::Stdio {
                command: format!("/usr/bin/python3 {}", script.display()),
            },
            None,
        ))
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(token_path(&server, "ui_persist_http")).unwrap(),
        secret
    );

    server.process.kill().unwrap();
    server.process.wait().unwrap();
    server.process = Server::spawn(&server.dir, &server.token);
    server.ready().await;
    let admin = server.host();
    let Reply::Services(items) = admin.call(ext(Op::Services)).await.unwrap() else {
        panic!()
    };
    let http = items
        .iter()
        .find(|service| service.name == "ui_persist_http")
        .expect("http server survives restart");
    assert!(http.authenticated);
    assert_eq!(http.origin, "https://example.org");
    assert!(
        items
            .iter()
            .any(|service| service.name == "ui_persist_stdio")
    );
    let Reply::Tools(tools) = admin
        .call(ext(Op::Tools {
            server: "ui_persist_stdio".into(),
        }))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(tools.iter().any(|tool| tool.name == "echo"));

    admin.call(remove("ui_persist_http")).await.unwrap();
    assert!(!token_path(&server, "ui_persist_http").exists());
    let reply_json = serde_json::to_string(&admin.call(ext(Op::Services)).await.unwrap()).unwrap();
    assert!(!reply_json.contains(secret));

    server.process.kill().unwrap();
    server.process.wait().unwrap();
    server.process = Server::spawn(&server.dir, &server.token);
    server.ready().await;
    let admin = server.host();
    let Reply::Services(items) = admin.call(ext(Op::Services)).await.unwrap() else {
        panic!()
    };
    assert!(
        !items
            .iter()
            .any(|service| service.name == "ui_persist_http")
    );
    assert!(
        items
            .iter()
            .any(|service| service.name == "ui_persist_stdio")
    );
    admin.call(remove("ui_persist_stdio")).await.unwrap();
}

#[tokio::test]
async fn non_admin_devices_cannot_add_or_remove_servers() {
    use aster_protocol::Enrollment;
    let server = fixture().await;
    let admin = server.host();
    let Reply::Invitation(invite) = admin
        .call(Call::Invite {
            role: Role::Maintainer,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    let key = admin
        .enroll(Enrollment {
            id: invite.id,
            code: invite.code,
            name: "reviewer".into(),
        })
        .await
        .unwrap();
    admin
        .call(Call::AuthorizeDevice {
            id: key.id.clone(),
            fingerprint: key.fingerprint.clone(),
        })
        .await
        .unwrap();
    let device = Host::new(&server.url, key.token).unwrap();
    device.call(ext(Op::Services)).await.unwrap();
    assert!(
        device
            .call(add(
                "ui_device",
                McpEndpointInput::Http {
                    url: "https://example.org/mcp".into()
                },
                None,
            ))
            .await
            .is_err()
    );
    assert!(device.call(remove("static_peer")).await.is_err());
    let Reply::Servers(names) = admin.call(ext(Op::Servers)).await.unwrap() else {
        panic!()
    };
    assert!(!names.iter().any(|name| name == "ui_device"));
    let Reply::Audit(entries) = admin.call(Call::Audit).await.unwrap() else {
        panic!()
    };
    assert!(entries.iter().any(|entry| entry.action == "forbidden"));
}

#[tokio::test]
async fn invalid_persisted_rows_are_skipped_without_failing_startup() {
    let mut server = fixture().await;
    server.process.kill().unwrap();
    server.process.wait().unwrap();
    let db_path = server.dir.path().join("runtime.sqlite");
    let store = aster_storage::Store::open(&db_path).unwrap();
    store
        .put_mcp_server("broken".into(), "{not-json".into())
        .await
        .unwrap();
    let missing_token = server.dir.path().join("missing.token");
    let invalid_http = aster_mcp::Server::http(
        "https://example.org/mcp".into(),
        Some(missing_token),
        None,
        aster_mcp::Protocol::Legacy,
    );
    store
        .put_mcp_server(
            "missing-token".into(),
            serde_json::to_string(&invalid_http).unwrap(),
        )
        .await
        .unwrap();
    let script = server.dir.path().join("mcp.py");
    let valid = aster_mcp::Server::stdio(
        PathBuf::from("/usr/bin/python3"),
        vec![script.display().to_string()],
        server.dir.path().to_path_buf(),
        None,
        aster_mcp::Protocol::Legacy,
    );
    store
        .put_mcp_server("valid".into(), serde_json::to_string(&valid).unwrap())
        .await
        .unwrap();
    store
        .put_mcp_server("static_peer".into(), serde_json::to_string(&valid).unwrap())
        .await
        .unwrap();
    drop(store);
    server.process = Server::spawn(&server.dir, &server.token);
    server.ready().await;
    let Reply::Servers(names) = server.host().call(ext(Op::Servers)).await.unwrap() else {
        panic!()
    };
    assert!(names.iter().any(|name| name == "static_peer"));
    assert!(names.iter().any(|name| name == "valid"));
    assert!(!names.iter().any(|name| name == "broken"));
    assert!(!names.iter().any(|name| name == "missing-token"));
    assert_eq!(names.len(), 2, "{names:?}");
}
