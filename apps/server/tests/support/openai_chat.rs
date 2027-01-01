use super::*;
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::mpsc,
};

async fn response(
    listener: &TcpListener,
    body: &'static str,
    content_type: &'static str,
    split_utf8: bool,
) -> Value {
    let (mut socket, _) = listener.accept().await.unwrap();
    let mut request = Vec::new();
    let mut buffer = [0; 4096];
    let header_end = loop {
        let n = socket.read(&mut buffer).await.unwrap();
        assert_ne!(n, 0);
        request.extend_from_slice(&buffer[..n]);
        if let Some(index) = request.windows(4).position(|w| w == b"\r\n\r\n") {
            break index + 4;
        }
    };
    let headers = std::str::from_utf8(&request[..header_end])
        .unwrap()
        .to_ascii_lowercase();
    let length: usize = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    while request.len() < header_end + length {
        let n = socket.read(&mut buffer).await.unwrap();
        assert_ne!(n, 0);
        request.extend_from_slice(&buffer[..n]);
    }
    let body_offset = header_end;
    let value: Value = serde_json::from_slice(&request[body_offset..body_offset + length]).unwrap();
    let header = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    socket.write_all(header.as_bytes()).await.unwrap();
    if split_utf8 {
        let position = body.find('你').unwrap() + '你'.len_utf8() - 1;
        socket
            .write_all(&body.as_bytes()[..position])
            .await
            .unwrap();
        socket
            .write_all(&body.as_bytes()[position..])
            .await
            .unwrap();
    } else {
        socket.write_all(body.as_bytes()).await.unwrap();
    }
    value
}

#[tokio::test]
async fn openai_chat_streams_history_choices_images_and_usage_without_cli() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let fake = tokio::spawn(async move {
        let first = response(&listener, "data: {\"model\":\"configured-small\",\"choices\":[{\"delta\":{\"content\":\"first\"}}]}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":11,\"completion_tokens\":2,\"prompt_tokens_details\":{\"cached_tokens\":1}}}\n\ndata: [DONE]\n", "text/event-stream", false).await;
        tx.send(first).unwrap();
        let second = response(&listener, "data: {\"model\":\"configured-choice\",\"choices\":[{\"delta\":{\"content\":\"hello 你\"}}]}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":17,\"completion_tokens\":4,\"prompt_tokens_details\":{\"cached_tokens\":3}}}\n\ndata: [DONE]\n", "text/event-stream", true).await;
        tx.send(second).unwrap();
        let third = response(&listener, "{\"model\":\"sync-model\",\"choices\":[{\"message\":{\"content\":\"nonstream\"}}],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":1}}", "application/json", false).await;
        tx.send(third).unwrap();
    });
    let server = Server::start_with(|root, config| {
        let common = format!("cwd=\"{}\"\ntimeout_secs=20\nprotocol=\"openai-chat\"\nbase_url=\"http://{addr}/v1\"\nprovider=\"fixture\"\n", root.join("project").display());
        config.push_str(&format!("\n[agents.chat]\n{common}model=\"configured-small\"\nmodel_allowlist=[\"configured-small\",\"configured-choice\"]\nreasoning_efforts=[\"low\",\"high\"]\n"));
        config.push_str(&format!("\n[agents.chat_sync]\n{common}model=\"sync-model\"\nstream=false\n"));
    }).await;
    let host = server.host();
    let session = server.session("chat").await;
    host.call(Call::SubmitWithOptions {
        session: session.clone(),
        id: Uuid::new_v4().to_string(),
        prompt: "first prompt".into(),
        files: vec![],
        memories: vec![],
        options: Default::default(),
    })
    .await
    .unwrap();
    let first = server
        .wait(&session, |items| items[0].state == "completed")
        .await;
    assert_eq!(first[0].output, "first");
    let Reply::TurnChoices(choices) = host
        .call(Call::TurnChoices {
            agent: "chat".into(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        choices
            .models
            .iter()
            .any(|choice| choice.model == "configured-choice"
                && choice.reasoning_efforts.contains(&"high".into()))
    );
    assert!(
        host.call(Call::SubmitWithOptions {
            session: session.clone(),
            id: Uuid::new_v4().to_string(),
            prompt: "unsupported permission mode".into(),
            files: vec![],
            memories: vec![],
            options: aster_protocol::TurnOptions {
                permission_mode: Some(aster_protocol::PermissionMode::Plan),
                ..Default::default()
            },
        })
        .await
        .is_err(),
        "non-Pi protocols must reject permission modes"
    );
    host.call(Call::SubmitWithOptions {
        session: session.clone(),
        id: Uuid::new_v4().to_string(),
        prompt: "second prompt".into(),
        files: vec![],
        memories: vec![],
        options: aster_protocol::TurnOptions {
            model: Some("configured-choice".into()),
            reasoning_effort: Some("high".into()),
            permission_mode: None,
        },
    })
    .await
    .unwrap();
    let items = server
        .wait(&session, |items| {
            items
                .iter()
                .any(|item| item.prompt == "second prompt" && item.state == "completed")
        })
        .await;
    assert_eq!(
        items
            .iter()
            .find(|item| item.prompt == "second prompt")
            .unwrap()
            .output,
        "hello 你"
    );
    let first_request = rx.recv().await.unwrap();
    assert_eq!(first_request["model"], "configured-small");
    assert_eq!(first_request["stream"], true);
    let second_request = rx.recv().await.unwrap();
    assert_eq!(second_request["model"], "configured-choice");
    assert_eq!(second_request["reasoning_effort"], "high");
    assert!(
        second_request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "assistant" && m["content"] == "first")
    );
    let Reply::Usage(rows) = host
        .call(Call::Usage {
            session: Some(session.clone()),
            since: 0,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(rows.iter().any(|row| row.model == "configured-choice"
        && row.input == 17
        && row.cached == 3
        && row.output == 4));

    let sync = server.session("chat_sync").await;
    host.call(submit(&sync)).await.unwrap();
    let completed = server
        .wait(&sync, |items| items[0].state == "completed")
        .await;
    assert_eq!(completed[0].output, "nonstream");
    let sync_request = rx.recv().await.unwrap();
    assert_eq!(sync_request["stream"], false);
    fake.await.unwrap();
}
