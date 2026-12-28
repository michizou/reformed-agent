/// Answers each request with the next of `answers`, and the last one from then on.
async fn adapter_answered_with(answers: &[(u16, Value)]) -> (MockServer, TelegramAdapter) {
    let server = MockServer::start().await;
    for (at, (status, body)) in answers.iter().enumerate() {
        let answer = Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(*status).set_body_json(body));
        if at + 1 < answers.len() {
            answer.up_to_n_times(1).mount(&server).await;
        } else {
            answer.mount(&server).await;
        }
    }
    let mut config = test_config();
    config.parse_markdown = true;
    let mut adapter = test_adapter(config);
    adapter.api_base = server.uri();
    (server, adapter)
}

fn accepted() -> (u16, Value) {
    let body = serde_json::json!({ "ok": true, "result": { "message_id": 7 } });
    (200, body)
}

fn refused(status: u16, description: &str) -> (u16, Value) {
    let body = serde_json::json!({ "ok": false, "description": description });
    (status, body)
}

const PARSE_ERROR: &str = "Bad Request: can't parse entities: Character '.' is reserved";

async fn request_bodies(server: &MockServer) -> Vec<Value> {
    let requests = server.received_requests().await.expect("requests");
    requests
        .iter()
        .map(|request| request.body_json().expect("json body"))
        .collect()
}

#[tokio::test]
async fn a_reply_shows_its_markdown_as_telegram_formatting() {
    let (server, adapter) = adapter_answered_with(&[accepted()]).await;
    let reply = "**粗体** *斜体* ~~删除线~~ [link](https://example.org)\n> 引用\n\n```python\nprint(\"你好\")\n```";
    adapter
        .send_message("123", reply, None)
        .await
        .expect("sent");
    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["parse_mode"], "MarkdownV2");
    assert_eq!(
        bodies[0]["text"],
        "*粗体* _斜体_ ~删除线~ [link](https://example.org)\n>引用\n\n```python\nprint(\"你好\")\n```"
    );
}

#[tokio::test]
async fn a_long_reply_is_sent_in_messages_that_fit() {
    let (server, adapter) = adapter_answered_with(&[accepted()]).await;
    let reply = "**bold** 1.5\n".repeat(400);
    let ids = adapter
        .send_text("123", &reply, Some("MarkdownV2"), None)
        .await
        .expect("sent");
    adapter
        .edit_text("123", "7", &reply, Some("markdownv2"))
        .await
        .expect("edited");
    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), ids.len() + 1);
    let texts: Vec<&str> = bodies
        .iter()
        .map(|body| body["text"].as_str().expect("text"))
        .collect();
    assert!(texts
        .iter()
        .all(|text| text.encode_utf16().count() <= MAX_MESSAGE_LENGTH));
    let sent = texts[..ids.len()].join("\n");
    assert_eq!(sent.matches("*bold* 1\\.5").count(), 400);
    // An edit has one message, which shows the start.
    assert_eq!(texts[ids.len()], texts[0]);
}

#[tokio::test]
async fn text_that_telegram_cannot_parse_is_sent_once_more_as_plain_text() {
    for status in [200, 400] {
        let answers = [refused(status, PARSE_ERROR), accepted()];
        let (server, adapter) = adapter_answered_with(&answers).await;
        let ids = adapter
            .send_text("123", "**1.5**", Some("MarkdownV2"), Some(4))
            .await
            .expect("sent as plain text");
        assert_eq!(ids, [7]);
        let bodies = request_bodies(&server).await;
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[0]["text"], "*1\\.5*");
        assert_eq!(bodies[0]["parse_mode"], "MarkdownV2");
        assert_eq!(bodies[1]["text"], "**1.5**");
        assert!(bodies[1].get("parse_mode").is_none());
        assert_eq!(bodies[1]["reply_to_message_id"], 4);

        let (server, adapter) = adapter_answered_with(&answers).await;
        adapter
            .edit_text("123", "7", "**1.5**", Some("MarkdownV2"))
            .await
            .expect("edited as plain text");
        let bodies = request_bodies(&server).await;
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[1]["text"], "**1.5**");
        assert!(bodies[1].get("parse_mode").is_none());
    }
}

#[tokio::test]
async fn other_failures_are_not_sent_again() {
    for (answer, parse_mode) in [
        (
            refused(400, "Bad Request: chat not found"),
            Some("MarkdownV2"),
        ),
        (refused(500, "Internal Server Error"), Some("MarkdownV2")),
        (refused(400, PARSE_ERROR), None),
    ] {
        let (server, adapter) = adapter_answered_with(&[answer]).await;
        adapter
            .send_text("123", "1.5", parse_mode, None)
            .await
            .expect_err("the failure is reported");
        assert_eq!(request_bodies(&server).await.len(), 1);
    }
}

fn approval_request(command: &str, description: &str) -> GatewayApprovalRequest {
    GatewayApprovalRequest {
        request_id: "card-text-fixture".to_string(),
        session_key: "telegram-card-text-fixture".to_string(),
        command: command.to_string(),
        description: description.to_string(),
        pattern_key: "fixture".to_string(),
        pattern_keys: Vec::new(),
        allow_permanent: false,
    }
}

fn refusal(command: &str, description: &str) -> Option<&'static str> {
    let request = approval_request(command, description);
    approval_refusal_reason(&request, &approval_card_text(&request, true))
}

#[tokio::test]
async fn an_approval_card_shows_the_command_and_the_reason_exactly() {
    let command = "rm *.log\n\n# **all**\n  > rm *.tmp";
    let request = approval_request(
        command,
        "deletes *.log and [more](https://example.org)\n# two",
    );
    let (server, adapter) = adapter_answered_with(&[accepted()]).await;
    for chat in ["123", "@channel"] {
        adapter
            .send_approval_request(chat, &request, None, None)
            .await
            .expect("sent");
    }
    let bodies = request_bodies(&server).await;
    let card = format!("*Command approval required*\n\nCommand:\n```\n{command}\n```\n\nReason: deletes \\*\\.log and \\[more\\]\\(https://example\\.org\\)\n\\# two");
    assert_eq!(bodies[0]["text"], card);
    assert!(bodies[0].get("reply_markup").is_some());
    assert_eq!(
        bodies[1]["text"],
        format!("{card}\n\nReply with `/approve` or `/deny`\\.")
    );
    assert!(bodies[1].get("reply_markup").is_none());

    // A card that falls back to plain text keeps the exact command and its buttons.
    let (server, adapter) = adapter_answered_with(&[refused(400, PARSE_ERROR), accepted()]).await;
    adapter
        .send_approval_request("123", &request, None, None)
        .await
        .expect("sent as plain text");
    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 2);
    let text = bodies[1]["text"].as_str().expect("text");
    assert!(text.contains(&format!("```\n{command}\n```")), "{text}");
    assert_eq!(bodies[1]["reply_markup"], bodies[0]["reply_markup"]);
}

#[test]
fn an_approval_that_cannot_be_shown_exactly_is_refused() {
    let command = "a".repeat(APPROVAL_COMMAND_MAX_CHARS);
    let reason = "é".repeat(APPROVAL_DESCRIPTION_MAX_CHARS);
    assert_eq!(refusal(&command, &reason), None);
    assert_eq!(refusal("echo one\n\techo two", "two\nlines"), None);
    let long_command = refusal(&format!("{command}a"), "ok").expect("refused");
    assert!(long_command.contains("1800-character"));
    let long_reason = refusal("ls", &format!("{reason}é")).expect("refused");
    assert!(long_reason.contains("1200-character"));

    for hidden in [
        "a\0b",
        "a\rb",
        "\x1b[31m",
        "\u{85}",
        "\u{61c}",
        "\u{200b}",
        "\u{2028}",
        "\u{202e}",
        "\u{2066}",
        "\u{feff}",
        "\u{e0041}",
    ] {
        for refused in [refusal(hidden, "ok"), refusal("ls", hidden)] {
            assert!(
                refused.is_some_and(|reason| reason.contains("invisible")),
                "{hidden:?}"
            );
        }
    }
    for escaped in ["echo `id`", "a\\b"] {
        for refused in [refusal(escaped, "ok"), refusal("ls", escaped)] {
            assert!(
                refused.is_some_and(|reason| reason.contains("code-escape")),
                "{escaped}"
            );
        }
    }
}

#[test]
fn an_approval_card_that_needs_two_messages_is_refused() {
    let command = "a".repeat(APPROVAL_COMMAND_MAX_CHARS);
    // Each full stop is sent as two characters.
    let reason =
        |stops: usize| ".".repeat(stops) + &"b".repeat(APPROVAL_DESCRIPTION_MAX_CHARS - stops);
    let card = approval_card_text(&approval_request(&command, &reason(0)), true);
    let room = MAX_MESSAGE_LENGTH - to_telegram_markdown_v2(&card).encode_utf16().count();
    assert_eq!(refusal(&command, &reason(room)), None);
    assert!(refusal(&command, &reason(room + 1))
        .expect("refused")
        .contains("4096-character"));
}

#[tokio::test]
async fn a_command_too_long_to_show_is_denied_without_buttons() {
    let (server, adapter) = adapter_answered_with(&[accepted()]).await;
    let session = "telegram-card-too-long";
    approval::clear_session(session);
    let (tx, rx) = std::sync::mpsc::channel();
    approval::register_gateway_notify(session, move |request| {
        tx.send(request).expect("approval request should send");
    });
    let guard = std::thread::spawn(move || {
        approval::check_all_command_guards_with_context(
            &format!("rm -rf /tmp/{}", "x".repeat(APPROVAL_COMMAND_MAX_CHARS)),
            "local",
            approval::CommandGuardContext {
                gateway: true,
                ask: true,
                session_key: Some(session.to_string()),
                gateway_approval_timeout: Duration::from_secs(10),
                tirith_result: Ok(Some(approval::TirithResult::allow())),
                ..approval::CommandGuardContext::default()
            },
            None,
        )
        .expect("approval guard should return")
    });
    let mut pending = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("gateway approval notify should fire");
    pending.description = "hidden\u{202e}text".to_string();

    adapter
        .send_approval_request("123:77", &pending, Some(42), None)
        .await
        .expect("notice sent");
    assert!(!approval::has_blocking_approval(session));
    let result = guard.join().expect("approval guard thread should join");
    assert!(!result.approved && !result.user_approved);
    assert!(adapter.approval_state.lock().unwrap().is_empty());

    let bodies = request_bodies(&server).await;
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["message_thread_id"], 77);
    assert_eq!(bodies[0]["reply_to_message_id"], 42);
    assert!(bodies[0].get("reply_markup").is_none() && bodies[0].get("parse_mode").is_none());
    let text = bodies[0]["text"].as_str().expect("text");
    let preview = "x".repeat(APPROVAL_REFUSAL_PREVIEW_CHARS - "rm -rf /tmp/...".len());
    assert!(text.contains("1800-character"), "{text}");
    assert!(
        text.contains(&format!("\nrm -rf /tmp/{preview}...\n")),
        "{text}"
    );
    assert!(
        text.ends_with("Reason preview: hidden\\u{202e}text"),
        "{text}"
    );
    approval::unregister_gateway_notify(session);
    approval::clear_session(session);
}
