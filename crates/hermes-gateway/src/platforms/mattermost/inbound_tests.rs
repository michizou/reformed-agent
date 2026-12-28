// SPDX-License-Identifier: MIT
// See LICENSE and NOTICE for copyright notices and Reformed Agent attribution.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use hermes_config::PlatformConfig;
use hermes_core::traits::PlatformAdapter;
use reqwest::Client;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::dm::DmManager;
use crate::gateway::GatewayConfig;
use crate::session::SessionConfig;
use crate::SessionManager;

fn test_adapter(server_url: String) -> MattermostAdapter {
    let mut adapter = MattermostAdapter::new(super::super::MattermostConfig {
        server_url,
        token: "test-token".to_string(),
        team_id: None,
        proxy: crate::adapter::AdapterProxyConfig::default(),
        reply_to_mode: "off".to_string(),
    })
    .unwrap();
    adapter.client = Client::builder().no_proxy().build().unwrap();
    adapter
}

fn identity() -> MattermostBotIdentity {
    MattermostBotIdentity {
        user_id: "bot-user".to_string(),
        username: "hermes6".to_string(),
    }
}

fn incoming(message: &str, channel_id: &str, is_dm: bool) -> IncomingMattermostMessage {
    IncomingMattermostMessage {
        post_id: "post-1".to_string(),
        channel_id: channel_id.to_string(),
        user_id: "user-1".to_string(),
        message: message.to_string(),
        thread_id: Some("root-1".to_string()),
        is_bot: false,
        is_dm,
    }
}

#[test]
fn policy_reads_require_mention_and_channel_lists() {
    let default = MattermostInboundPolicy::from_platform_config(&PlatformConfig::default());
    assert!(default.require_mention);
    assert!(default.free_response_channels.is_empty());
    assert!(default.allowed_channels.is_empty());

    let mut platform = PlatformConfig::default();
    platform
        .extra
        .insert("require_mention".into(), json!("false"));
    platform.extra.insert(
        "free_response_channels".into(),
        json!("chan-a, chan-b\nchan-c"),
    );
    platform
        .extra
        .insert("allowed_channels".into(), json!(["chan-a", "chan-z", 7]));
    let policy = MattermostInboundPolicy::from_platform_config(&platform);
    assert!(!policy.require_mention);
    assert!(policy.free_response_channels.contains("chan-b"));
    assert!(policy.free_response_channels.contains("chan-c"));
    assert!(policy.allowed_channels.contains("chan-z"));
    assert_eq!(policy.allowed_channels.len(), 2);

    platform.require_mention = Some(true);
    platform.extra.insert("require_mention".into(), json!("no"));
    assert!(
        MattermostInboundPolicy::from_platform_config(&platform).require_mention,
        "the typed field wins over the extra value"
    );

    platform.extra.insert("require_mention".into(), json!("  "));
    platform.require_mention = None;
    assert!(
        MattermostInboundPolicy::from_platform_config(&platform).require_mention,
        "a blank extra value keeps the default"
    );

    platform
        .extra
        .insert("require_mention".into(), json!(false));
    assert!(!MattermostInboundPolicy::from_platform_config(&platform).require_mention);
}

#[test]
fn inbound_conversion_applies_mention_gating_and_sender_flags() {
    let id = identity();
    let policy = MattermostInboundPolicy::default();

    let (routed, sender) = gateway_inbound_message(
        incoming("@HERMES6 hello @bot-user", "chan-1", false),
        &id,
        &policy,
    )
    .expect("mentioned channel post");
    assert_eq!(routed.platform, "mattermost");
    assert_eq!(routed.chat_id, "chan-1");
    assert_eq!(routed.user_id, "user-1");
    assert_eq!(routed.text, "hello");
    assert_eq!(routed.message_id.as_deref(), Some("post-1"));
    assert_eq!(routed.thread_id.as_deref(), Some("root-1"));
    assert!(!routed.is_dm);
    assert!(!sender.is_bot);
    assert!(!sender.is_forwarded);

    assert!(gateway_inbound_message(incoming("hello", "chan-1", false), &id, &policy).is_none());

    let mut bot_post = incoming("@hermes6 ping", "chan-1", false);
    bot_post.is_bot = true;
    let (_, sender) = gateway_inbound_message(bot_post, &id, &policy).expect("bot post");
    assert!(sender.is_bot);

    let mut own = incoming("@hermes6 self", "chan-1", false);
    own.user_id = "bot-user".to_string();
    assert!(gateway_inbound_message(own, &id, &policy).is_none());

    let (direct, _) = gateway_inbound_message(incoming("hello", "dm-1", true), &id, &policy)
        .expect("DM without mention");
    assert!(direct.is_dm);
    assert_eq!(direct.chat_id, "dm-1");

    let (command, _) =
        gateway_inbound_message(incoming(" /new", "dm-1", true), &id, &policy).expect("command");
    assert_eq!(command.text, "/new");

    let free_policy = MattermostInboundPolicy {
        free_response_channels: HashSet::from(["chan-2".to_string()]),
        ..policy.clone()
    };
    assert!(
        gateway_inbound_message(incoming("hello", "chan-2", false), &id, &free_policy).is_some()
    );

    let open_policy = MattermostInboundPolicy {
        require_mention: false,
        ..policy.clone()
    };
    assert!(
        gateway_inbound_message(incoming("hello", "chan-1", false), &id, &open_policy).is_some()
    );

    let allowed_policy = MattermostInboundPolicy {
        allowed_channels: HashSet::from(["chan-1".to_string()]),
        ..free_policy.clone()
    };
    assert!(gateway_inbound_message(
        incoming("@hermes6 ok", "chan-1", false),
        &id,
        &allowed_policy
    )
    .is_some());
    assert!(gateway_inbound_message(
        incoming("@hermes6 no", "chan-2", false),
        &id,
        &allowed_policy
    )
    .is_none());
}

#[test]
fn identity_requires_a_non_empty_user_id() {
    assert_eq!(
        MattermostBotIdentity::from_me(&json!({"id": " bot-user ", "username": " hermes6 "})),
        Some(identity())
    );
    assert_eq!(
        MattermostBotIdentity::from_me(&json!({"id": "bot-user"})),
        Some(MattermostBotIdentity {
            user_id: "bot-user".to_string(),
            username: String::new()
        })
    );
    assert!(MattermostBotIdentity::from_me(&json!({"id": "  "})).is_none());
    assert!(MattermostBotIdentity::from_me(&json!({"username": "hermes6"})).is_none());
}

#[test]
fn seen_posts_drops_redeliveries_and_bounds_the_guard() {
    let mut seen = SeenPosts::default();
    assert!(!seen.is_duplicate("post-1"));
    assert!(seen.is_duplicate("post-1"));
    assert!(!seen.is_duplicate("post-2"));
    for index in 0..SEEN_POSTS_LIMIT {
        assert!(!seen.is_duplicate(&format!("filler-{index}")));
    }
    assert!(seen.order.len() <= SEEN_POSTS_LIMIT);
    assert!(
        !seen.is_duplicate("post-1"),
        "evicted ids can be seen again"
    );
}

#[derive(Clone)]
struct MockMattermost {
    addr: std::net::SocketAddr,
    posts: Arc<Mutex<Vec<Value>>>,
    ws_delivered: Arc<AtomicBool>,
}

async fn respond_json(stream: &mut tokio::net::TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

async fn start_mock_mattermost(
    me_body: &'static str,
    ws_events: Vec<String>,
    ws_reject: bool,
) -> MockMattermost {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let posts = Arc::new(Mutex::new(Vec::new()));
    let ws_delivered = Arc::new(AtomicBool::new(false));
    let mock = MockMattermost {
        addr,
        posts: posts.clone(),
        ws_delivered: ws_delivered.clone(),
    };
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let posts = posts.clone();
            let ws_delivered = ws_delivered.clone();
            let ws_events = ws_events.clone();
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                let head_len = loop {
                    let size = match stream.peek(&mut buffer).await {
                        Ok(0) | Err(_) => return,
                        Ok(size) => size,
                    };
                    if let Some(pos) = find_bytes(&buffer[..size], b"\r\n\r\n") {
                        break pos + 4;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                };
                let head = String::from_utf8_lossy(&buffer[..head_len]).to_string();
                let mut request_line = head.lines().next().unwrap_or("").split_whitespace();
                let method = request_line.next().unwrap_or("");
                let path = request_line.next().unwrap_or("");
                if path == "/api/v4/websocket" {
                    if ws_reject {
                        respond_json(&mut stream, "401 Unauthorized", "").await;
                        return;
                    }
                    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                        return;
                    };
                    let _ = ws.next().await;
                    for event in ws_events {
                        if ws.send(Message::Text(event.into())).await.is_err() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    ws_delivered.store(true, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    let _ = ws.close(None).await;
                    return;
                }
                let mut raw = vec![0u8; head_len];
                if stream.read_exact(&mut raw).await.is_err() {
                    return;
                }
                let content_length = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                let mut body = vec![0u8; content_length];
                if content_length > 0 && stream.read_exact(&mut body).await.is_err() {
                    return;
                }
                let body = String::from_utf8_lossy(&body);
                match (method, path) {
                    ("GET", "/api/v4/users/me") => {
                        respond_json(&mut stream, "200 OK", me_body).await;
                    }
                    ("POST", "/api/v4/posts") => {
                        if let Ok(value) = serde_json::from_str::<Value>(&body) {
                            posts.lock().unwrap().push(value);
                        }
                        respond_json(&mut stream, "201 Created", r#"{"id":"reply-1"}"#).await;
                    }
                    _ => respond_json(&mut stream, "404 Not Found", "{}").await,
                }
            });
        }
    });
    mock
}

fn posted_event(
    channel_type: &str,
    post_id: &str,
    channel_id: &str,
    user_id: &str,
    message: &str,
) -> String {
    json!({
        "event": "posted",
        "data": {
            "channel_type": channel_type,
            "post": json!({
                "id": post_id,
                "channel_id": channel_id,
                "user_id": user_id,
                "message": message,
            }).to_string(),
        }
    })
    .to_string()
}

async fn wait_for(predicate: impl Fn() -> bool) {
    for _ in 0..200 {
        if predicate() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("condition was not met");
}

#[tokio::test]
async fn poll_gateway_routes_mattermost_dm_and_replies() {
    let mock = start_mock_mattermost(
        r#"{"id":"bot-user","username":"hermes6"}"#,
        vec![
            posted_event("D", "post-1", "dm-channel", "user-1", "ping"),
            posted_event("D", "post-1", "dm-channel", "user-1", "ping"),
        ],
        false,
    )
    .await;
    let adapter = Arc::new(test_adapter(format!("http://{}", mock.addr)));

    let mut dm = DmManager::with_ignore_behavior();
    dm.authorize_user_for_platform("mattermost", "user-1");
    let gateway = Arc::new(Gateway::new(
        Arc::new(SessionManager::new(SessionConfig::default())),
        dm,
        GatewayConfig::default(),
    ));
    gateway
        .set_message_handler_with_context(Arc::new(|messages, context| {
            Box::pin(async move {
                assert_eq!(context.platform, "mattermost");
                assert_eq!(context.chat_id, "dm-channel");
                let text = messages
                    .last()
                    .and_then(|message| message.content.as_deref())
                    .unwrap_or_default()
                    .to_string();
                Ok(format!("Echo: {text}"))
            })
        }))
        .await;
    gateway
        .register_adapter("mattermost", adapter.clone())
        .await;
    adapter.start().await.unwrap();
    let poll = tokio::spawn({
        let adapter = adapter.clone();
        let gateway = gateway.clone();
        async move {
            adapter
                .poll_gateway(gateway, MattermostInboundPolicy::default())
                .await;
        }
    });

    wait_for(|| !mock.posts.lock().unwrap().is_empty()).await;
    let posts = mock.posts.lock().unwrap().clone();
    assert_eq!(posts.len(), 1, "the duplicate post id is dropped");
    assert_eq!(posts[0]["channel_id"], "dm-channel");
    assert_eq!(posts[0]["message"], "Echo: ping");

    poll.abort();
    adapter.stop().await.unwrap();
}

#[tokio::test]
async fn poll_gateway_reports_routing_errors_without_stopping() {
    let mock = start_mock_mattermost(
        r#"{"id":"bot-user","username":"hermes6"}"#,
        vec![posted_event("D", "post-1", "dm-channel", "user-1", "ping")],
        false,
    )
    .await;
    let adapter = Arc::new(test_adapter(format!("http://{}", mock.addr)));
    let mut dm = DmManager::with_ignore_behavior();
    dm.authorize_user_for_platform("mattermost", "user-1");
    let gateway = Arc::new(Gateway::new(
        Arc::new(SessionManager::new(SessionConfig::default())),
        dm,
        GatewayConfig::default(),
    ));
    gateway
        .set_message_handler_with_context(Arc::new(|_, _| {
            Box::pin(async move {
                Err(hermes_core::errors::GatewayError::SendFailed(
                    "fixture handler failure".into(),
                ))
            })
        }))
        .await;
    gateway
        .register_adapter("mattermost", adapter.clone())
        .await;
    adapter.start().await.unwrap();
    let poll = tokio::spawn({
        let adapter = adapter.clone();
        let gateway = gateway.clone();
        async move {
            adapter
                .poll_gateway(gateway, MattermostInboundPolicy::default())
                .await;
        }
    });

    wait_for(|| mock.ws_delivered.load(Ordering::SeqCst)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        adapter.is_running(),
        "a routing error must not stop receiving"
    );
    poll.abort();
    adapter.stop().await.unwrap();
}

#[tokio::test]
async fn inbound_loop_retries_identity_and_waits_for_start() {
    let stopped = Arc::new(test_adapter("http://127.0.0.1:1".to_string()));
    assert!(tokio::time::timeout(
        Duration::from_millis(50),
        stopped.run_inbound_loop(MattermostInboundPolicy::default(), |_, _| {})
    )
    .await
    .is_err());

    let mock = start_mock_mattermost(r#"{"username":"hermes6"}"#, Vec::new(), false).await;
    let missing_id = Arc::new(test_adapter(format!("http://{}", mock.addr)));
    missing_id.start().await.unwrap();
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        missing_id.run_inbound_loop(MattermostInboundPolicy::default(), |_, _| {})
    )
    .await
    .is_err());

    let bad_url = Arc::new(test_adapter("https://[invalid host".to_string()));
    bad_url.start().await.unwrap();
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        bad_url.run_inbound_loop(MattermostInboundPolicy::default(), |_, _| {})
    )
    .await
    .is_err());
}

#[tokio::test]
async fn inbound_loop_stops_on_auth_error_and_waits_for_restart() {
    let mock = start_mock_mattermost(
        r#"{"id":"bot-user","username":"hermes6"}"#,
        Vec::new(),
        true,
    )
    .await;
    let adapter = Arc::new(test_adapter(format!("http://{}", mock.addr)));
    adapter.start().await.unwrap();
    let poll = tokio::spawn({
        let adapter = adapter.clone();
        async move {
            adapter
                .run_inbound_loop(MattermostInboundPolicy::default(), |_, _| {})
                .await;
        }
    });
    wait_for(|| !adapter.is_running()).await;
    poll.abort();
}

#[tokio::test]
async fn inbound_loop_delivers_mentioned_channel_posts_and_skips_others() {
    let mock = start_mock_mattermost(
        r#"{"id":"bot-user","username":"hermes6"}"#,
        vec![
            posted_event("O", "post-1", "chan-1", "user-1", "@hermes6 hello"),
            posted_event("O", "post-2", "chan-1", "user-1", "chatter"),
        ],
        false,
    )
    .await;
    let adapter = Arc::new(test_adapter(format!("http://{}", mock.addr)));
    adapter.start().await.unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let poll = tokio::spawn({
        let adapter = adapter.clone();
        async move {
            adapter
                .run_inbound_loop(
                    MattermostInboundPolicy::default(),
                    move |incoming, sender| {
                        let _ = tx.send((incoming, sender));
                    },
                )
                .await;
        }
    });

    let (incoming, sender) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("delivered mentioned post")
        .expect("channel open");
    assert_eq!(incoming.text, "hello");
    assert_eq!(incoming.message_id.as_deref(), Some("post-1"));
    assert!(!sender.is_bot);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        rx.try_recv().is_err(),
        "unmentioned channel post is skipped"
    );
    poll.abort();
    adapter.stop().await.unwrap();
}
