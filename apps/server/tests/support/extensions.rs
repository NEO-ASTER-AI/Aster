use super::*;
use aster_protocol::{ExtensionAction as Op, HookRequest, Role};
use serde_json::json;
fn ext(action: Op) -> Call {
    Call::Extension { action }
}
async fn fixture() -> Server {
    let mut s = Server::start().await;
    s.process.kill().unwrap();
    s.process.wait().unwrap();
    let dir = s.dir.path();
    let file = dir.join("config.toml");
    let mut config = std::fs::read_to_string(&file).unwrap();
    std::fs::write(dir.join("mcp.py"), include_str!("../../../../tests/mcp.py")).unwrap();
    config.push_str(&format!(
        r#"
[[skills]]
name="review"
description="Review"
instructions="Check {{{{input}}}}"
version=1
[mcp.peer]
program="/usr/bin/python3"
args=["mcp.py"]
cwd="{}"
"#,
        dir.display()
    ));
    std::fs::write(file, config).unwrap();
    s.process = Server::spawn(&s.dir, &s.token);
    s.ready().await;
    s
}
#[tokio::test]
async fn tool_discovery_validation_approval_and_change_detection() {
    let s = fixture().await;
    let h = s.host();
    let sid = s.session("text").await;
    let tools = ext(Op::Tools {
        server: "peer".into(),
    });
    assert!(!Role::Operator.permits(&tools));
    let Reply::Tools(items) = h.call(tools).await.unwrap() else {
        panic!()
    };
    assert_eq!(items[0].name, "echo");
    let invoke = |arguments| {
        ext(Op::Invoke {
            server: "peer".into(),
            tool: "echo".into(),
            session: sid.clone(),
            arguments,
        })
    };
    assert!(h.call(invoke(json!({"message":12}))).await.is_err());
    for (allow, change) in [(false, false), (true, false), (true, true)] {
        let Reply::Approval(a) = h.call(invoke(json!({"message":"once"}))).await.unwrap() else {
            panic!()
        };
        if change {
            std::fs::write(s.dir.path().join("modified"), "").unwrap()
        } else {
            assert!(!s.dir.path().join("calls").exists())
        }
        h.call(Call::Decide {
            id: a.id.clone(),
            allow,
        })
        .await
        .unwrap();
        if !allow {
            continue;
        }
        let result = timeout(Duration::from_secs(30), async {
            loop {
                if let Ok(Reply::ToolResult(v)) = h
                    .call(ext(Op::Result {
                        approval: a.id.clone(),
                    }))
                    .await
                {
                    return v;
                }
                sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .unwrap();
        if change {
            assert_eq!(result["isError"], true)
        } else {
            assert_eq!(result["content"][0]["text"], "once")
        }
    }
    assert_eq!(
        std::fs::read_to_string(s.dir.path().join("calls")).unwrap(),
        "once"
    );
}
#[tokio::test]
async fn skills_and_scheduled_bots_use_real_server_queue() {
    let s = fixture().await;
    let h = s.host();
    let sid = s.session("text").await;
    let Reply::Catalog(items) = h.call(ext(Op::Catalog)).await.unwrap() else {
        panic!()
    };
    let install = |digest| {
        ext(Op::Install {
            name: "review".into(),
            digest,
        })
    };
    assert!(h.call(install("stale".into())).await.is_err());
    let call = install(items[0].digest.clone());
    assert!(!Role::Reviewer.permits(&call));
    h.call(call).await.unwrap();
    let req = ext(Op::UseSkill {
        name: "review".into(),
        session: sid.clone(),
        input: "input".into(),
        request_id: Uuid::new_v4().to_string(),
    });
    let Reply::Task(task) = h.call(req.clone()).await.unwrap() else {
        panic!()
    };
    assert_eq!(task.prompt, "Check input");
    h.call(ext(Op::Uninstall {
        name: "review".into(),
    }))
    .await
    .unwrap();
    assert!(h.call(req).await.is_err());
    let Reply::Routines(bots) = h
        .call(ext(Op::Create {
            name: "check".into(),
            prompt: "test".into(),
            seconds: 3600,
            session: sid.clone(),
        }))
        .await
        .unwrap()
    else {
        panic!()
    };
    let id = bots[0].id.clone();
    let webhook = |enabled| {
        ext(Op::Webhook {
            id: id.clone(),
            enabled,
        })
    };
    let Reply::Hook { key } = h.call(webhook(true)).await.unwrap() else {
        panic!()
    };
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let trigger = |id: String| {
        client
            .post(format!("{}/v1/hook", s.url))
            .bearer_auth(&key)
            .json(&HookRequest { request_id: id })
            .send()
    };
    let request = Uuid::new_v4().to_string();
    for _ in 0..2 {
        assert_eq!(trigger(request.clone()).await.unwrap().status(), 200)
    }
    assert_eq!(
        trigger(Uuid::new_v4().to_string()).await.unwrap().status(),
        403
    );
    h.call(webhook(false)).await.unwrap();
    assert_eq!(trigger(request).await.unwrap().status(), 403);
    let tasks = s
        .wait(&sid, |items| {
            items.len() == 2 && items[1].state == "completed"
        })
        .await;
    assert_eq!(tasks[1].prompt, "test");
    h.call(ext(Op::Enable {
        id: id.clone(),
        enabled: false,
    }))
    .await
    .unwrap();
    assert!(
        h.call(ext(Op::Trigger {
            id: id.clone(),
            request_id: Uuid::new_v4().to_string()
        }))
        .await
        .is_err()
    );
    let Reply::Routines(items) = h.call(ext(Op::Remove { id })).await.unwrap() else {
        panic!()
    };
    assert!(items.is_empty());
}
