/// Each request: 60,000 Haiku prompt tokens, $0.006.
struct SixMilliDollarHaiku {
    calls: std::sync::atomic::AtomicUsize,
}

fn six_milli_dollar_usage() -> UsageStats {
    UsageStats {
        prompt_tokens: 60_000,
        total_tokens: 60_000,
        ..UsageStats::default()
    }
}

#[async_trait::async_trait]
impl LlmProvider for SixMilliDollarHaiku {
    async fn chat_completion(
        &self,
        _messages: &[Message],
        _tools: &[ToolSchema],
        _max_tokens: Option<u32>,
        _temperature: Option<f64>,
        _model: Option<&str>,
        _extra_body: Option<&serde_json::Value>,
    ) -> Result<hermes_core::LlmResponse, AgentError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(hermes_core::LlmResponse {
            message: Message::assistant("done"),
            usage: Some(six_milli_dollar_usage()),
            model: "claude-haiku-5-5".to_string(),
            finish_reason: Some("end_turn".to_string()),
        })
    }

    fn chat_completion_stream(
        &self,
        _messages: &[Message],
        _tools: &[ToolSchema],
        _max_tokens: Option<u32>,
        _temperature: Option<f64>,
        _model: Option<&str>,
        _extra_body: Option<&serde_json::Value>,
    ) -> futures::stream::BoxStream<'static, Result<StreamChunk, AgentError>> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        futures::StreamExt::boxed(futures::stream::iter(vec![
            Ok(StreamChunk {
                delta: Some(hermes_core::StreamDelta {
                    content: Some("done".to_string()),
                    tool_calls: None,
                    extra: None,
                }),
                finish_reason: None,
                usage: None,
            }),
            Ok(StreamChunk {
                delta: None,
                finish_reason: Some("stop".into()),
                usage: Some(six_milli_dollar_usage()),
            }),
        ]))
    }
}

fn capped_haiku_agent(cap: f64) -> (AgentLoop, Arc<SixMilliDollarHaiku>, tempfile::TempDir) {
    let mut config = AgentConfig {
        model: "anthropic:claude-haiku-5-5".to_string(),
        skip_memory: true,
        skip_context_files: true,
        max_cost_usd: Some(cap),
        ..AgentConfig::default()
    };
    let home = isolate_route_learning_home(&mut config);
    let provider = Arc::new(SixMilliDollarHaiku {
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let agent = AgentLoop::new(config, Arc::new(ToolRegistry::new()), provider.clone());
    (agent, provider, home)
}

fn tripped(result: &AgentResult) -> bool {
    result.messages.iter().any(|m| {
        m.content
            .as_deref()
            .is_some_and(|text| text.starts_with("Cost guard tripped"))
    })
}

#[tokio::test]
async fn a_named_budget_survives_two_runs_and_a_process_restart() {
    const CHILD: &str = "HERMES_SYNTHETIC_BUDGET_TEST_STEP";
    const ROOT: &str = "HERMES_SYNTHETIC_BUDGET_TEST_ROOT";
    if let Ok(step) = std::env::var(CHILD) {
        let home = std::path::PathBuf::from(std::env::var_os(ROOT).unwrap());
        let (mut agent, provider, _isolated) = capped_haiku_agent(0.01);
        agent.config.session_id = Some("fixture".into());
        let agent = agent.with_session_budget_root(home.clone());
        let prompt = vec![Message::user("fabricated turn")];
        let result = if step == "second" {
            agent.run_stream(prompt, None, Some(Box::new(|_| {}))).await
        } else {
            agent.run(prompt, None).await
        }
        .unwrap();
        assert_eq!(tripped(&result), step != "first");
        let delta = result.session_cost_usd.unwrap();
        assert!((delta - if step == "third" { 0.0 } else { 0.006 }).abs() < 1e-9);
        assert_eq!(
            provider.calls.load(std::sync::atomic::Ordering::SeqCst),
            usize::from(step != "third")
        );
        let store = crate::SessionPersistence::new(home);
        let total = store.session_spend_usd("fixture").unwrap();
        assert!((total - if step == "first" { 0.006 } else { 0.012 }).abs() < 1e-9);
        assert_eq!(store.session_spend_usd("different-session").unwrap(), 0.0);
        if step == "third" {
            store.reset_session_spend("fixture").unwrap();
            assert_eq!(store.session_spend_usd("fixture").unwrap(), 0.0);
        }
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let thread = std::thread::current();
    for step in ["first", "second", "third"] {
        let output = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", thread.name().unwrap(), "--nocapture"])
            .env(CHILD, step)
            .env(ROOT, root.path())
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{step}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }
}

#[tokio::test]
async fn the_cost_cap_counts_what_earlier_runs_of_the_session_spent() {
    let (agent, _provider, _home) = capped_haiku_agent(0.01);
    let first = agent
        .run(vec![Message::user("one")], None)
        .await
        .expect("first run");
    assert!(first.finished_naturally, "$0.006 is under the $0.01 cap");
    let first_cost = first.session_cost_usd.expect("priced");

    agent.set_session_spent_usd(first_cost);
    let second = agent
        .run(vec![Message::user("two")], None)
        .await
        .expect("second run");
    assert!(
        !second.finished_naturally,
        "$0.006 earlier plus $0.006 now passes the $0.01 cap"
    );
    assert!(tripped(&second));
    let second_cost = second.session_cost_usd.expect("priced");
    assert!(
        (second_cost - 0.006).abs() < 1e-9,
        "a run reports its own spend, not the session's: {second_cost}"
    );
}

#[tokio::test]
async fn a_rejected_attempt_preserves_confirmed_spend_and_unblocks_the_next_request() {
    let home = tempfile::tempdir().unwrap();
    let (mut agent, _, _config_home) = capped_haiku_agent(0.03);
    agent.config.session_id = Some("fixture".into());
    let agent = agent.with_session_budget_root(home.path().into());
    let store = crate::SessionPersistence::new(home.path());
    let held = store.lock_session_budget("fixture").unwrap();
    assert!(store.reset_session_spend("fixture").is_err());
    drop(held);
    agent.run(vec![Message::user("one")], None).await.unwrap();
    assert!(agent
        .metered_completion(async { Err(AgentError::AuthFailed("fixture rejection".into())) })
        .await
        .is_err());
    assert!((store.session_spend_usd("fixture").unwrap() - 0.006).abs() < 1e-9);
    agent.run(vec![Message::user("two")], None).await.unwrap();
    assert!((store.session_spend_usd("fixture").unwrap() - 0.012).abs() < 1e-9);
}

#[tokio::test]
async fn a_failed_charge_blocks_another_request_until_explicit_reset() {
    use std::sync::atomic::Ordering;
    let home = tempfile::tempdir().unwrap();
    let store = crate::SessionPersistence::new(home.path());
    assert_eq!(store.session_spend_usd("fixture").unwrap(), 0.0);
    let conn = rusqlite::Connection::open(store.db_path()).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER reject_charge BEFORE UPDATE OF spent_usd ON sessions
        BEGIN SELECT RAISE(ABORT, 'synthetic write failure'); END;",
    )
    .unwrap();
    let (mut agent, provider, _isolated) = capped_haiku_agent(0.01);
    agent.config.session_id = Some("fixture".into());
    let agent = agent.with_session_budget_root(home.path().into());
    assert!(agent.run(vec![Message::user("one")], None).await.is_err());
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    conn.execute_batch("DROP TRIGGER reject_charge").unwrap();
    let err = agent
        .run(vec![Message::user("two")], None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("unconfirmed spend"));
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    let running = store.lock_session_budget("fixture").unwrap();
    assert!(store.reset_session_spend("fixture").is_err());
    drop(running);
    store.reset_session_spend("fixture").unwrap();
    assert!(
        agent
            .run(vec![Message::user("new budget")], None)
            .await
            .unwrap()
            .finished_naturally
    );
    assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_streamed_run_counts_what_earlier_runs_of_the_session_spent() {
    let (agent, _provider, _home) = capped_haiku_agent(0.01);
    agent.set_session_spent_usd(0.006);
    let result = agent
        .run_stream(vec![Message::user("two")], None, Some(Box::new(|_| {})))
        .await
        .expect("streamed run");
    assert!(!result.finished_naturally);
    assert!(tripped(&result));
}

#[tokio::test]
async fn a_session_already_at_its_cap_makes_no_request() {
    use std::sync::atomic::Ordering;

    let (agent, provider, _home) = capped_haiku_agent(0.01);
    agent.set_session_spent_usd(0.01);
    let result = agent
        .run(vec![Message::user("three")], None)
        .await
        .expect("refused run");
    let streamed = agent
        .run_stream(vec![Message::user("four")], None, Some(Box::new(|_| {})))
        .await
        .expect("refused streamed run");

    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    for refused in [&result, &streamed] {
        assert!(!refused.finished_naturally);
        assert_eq!(refused.total_turns, 0);
        assert!(tripped(refused));
        assert_eq!(refused.session_cost_usd, Some(0.0));
    }
}

struct PartialUsageStallProvider;

#[async_trait::async_trait]
impl LlmProvider for PartialUsageStallProvider {
    async fn chat_completion(
        &self,
        _messages: &[Message],
        _tools: &[ToolSchema],
        _max_tokens: Option<u32>,
        _temperature: Option<f64>,
        _model: Option<&str>,
        _extra_body: Option<&serde_json::Value>,
    ) -> Result<hermes_core::LlmResponse, AgentError> {
        unreachable!("test exercises streaming interrupt path")
    }

    fn chat_completion_stream(
        &self,
        _messages: &[Message],
        _tools: &[ToolSchema],
        _max_tokens: Option<u32>,
        _temperature: Option<f64>,
        _model: Option<&str>,
        _extra_body: Option<&serde_json::Value>,
    ) -> futures::stream::BoxStream<'static, Result<StreamChunk, AgentError>> {
        use futures::StreamExt;
        let chunk = Ok(StreamChunk {
            delta: Some(hermes_core::StreamDelta {
                content: Some("partial".to_string()),
                tool_calls: None,
                extra: None,
            }),
            finish_reason: None,
            usage: Some(six_milli_dollar_usage()),
        });
        futures::stream::once(async move { chunk })
            .chain(futures::stream::pending())
            .boxed()
    }
}

#[tokio::test]
async fn a_stream_interrupt_propagates_budget_charge_failure() {
    let home = tempfile::tempdir().unwrap();
    let store = crate::SessionPersistence::new(home.path());
    assert_eq!(store.session_spend_usd("fixture").unwrap(), 0.0);
    let conn = rusqlite::Connection::open(store.db_path()).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER reject_charge BEFORE UPDATE OF spent_usd ON sessions
        BEGIN SELECT RAISE(ABORT, 'synthetic write failure'); END;",
    )
    .unwrap();
    let mut config = AgentConfig {
        model: "anthropic:claude-haiku-5-5".to_string(),
        session_id: Some("fixture".into()),
        skip_memory: true,
        skip_context_files: true,
        max_cost_usd: Some(0.05),
        ..AgentConfig::default()
    };
    let _isolated = isolate_route_learning_home(&mut config);
    let agent = AgentLoop::new(
        config,
        Arc::new(ToolRegistry::new()),
        Arc::new(PartialUsageStallProvider),
    )
    .with_session_budget_root(home.path().into());
    let interrupt = agent.interrupt.clone();
    let err = agent
        .run_stream(
            vec![Message::user("interrupt with usage")],
            None,
            Some(Box::new(move |_| interrupt.interrupt(None))),
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("synthetic write failure"),
        "expected budget charge failure on stream interrupt, got: {err}"
    );
}

/// A streamed turn against a Codex server that answers each request with the next of `replies`:
/// its result, the text it showed and the model each request asked for.
async fn codex_turn(
    budget_root: &std::path::Path,
    max_cost_usd: Option<f64>,
    max_retries: u32,
    replies: &[&str],
) -> (Result<AgentResult, AgentError>, String, Vec<String>) {
    let server = wiremock::MockServer::start().await;
    for reply in replies {
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(*reply))
            .up_to_n_times(1)
            .mount(&server)
            .await;
    }
    let mut config = AgentConfig {
        model: "openai:gpt-5.5".to_string(),
        session_id: Some("fixture".into()),
        skip_memory: true,
        skip_context_files: true,
        max_cost_usd,
        ..AgentConfig::default()
    };
    config.retry.max_retries = max_retries;
    config.retry.base_delay_ms = 0;
    config.retry.max_delay_ms = 0;
    config.retry.fallback_model = Some("openai:backup-model".to_string());
    let _isolated = isolate_route_learning_home(&mut config);
    let provider = CodexProvider::openai_pro("made-up-key", "gpt-5.5").with_base_url(server.uri());
    let agent = AgentLoop::new(config, Arc::new(ToolRegistry::new()), Arc::new(provider))
        .with_session_budget_root(budget_root.into());
    let shown = Arc::new(std::sync::Mutex::new(String::new()));
    let captured = Arc::clone(&shown);
    let result = agent
        .run_stream(
            vec![Message::user("fabricated turn")],
            None,
            Some(Box::new(move |chunk| {
                if let Some(text) = chunk.delta.and_then(|delta| delta.content) {
                    captured.lock().unwrap().push_str(&text);
                }
            })),
        )
        .await;
    let models = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| {
            let body: serde_json::Value = request.body_json().unwrap();
            body["model"].as_str().unwrap().to_string()
        })
        .collect();
    let shown = shown.lock().unwrap().clone();
    (result, shown, models)
}

/// Nothing was charged, and no unconfirmed charge is left to refuse the next request.
fn assert_budget_is_settled(budget_root: &std::path::Path) {
    let store = crate::SessionPersistence::new(budget_root);
    assert_eq!(store.session_spend_usd("fixture").unwrap(), 0.0);
    store.begin_budget_request("fixture").unwrap();
}

#[tokio::test]
async fn a_response_that_fails_before_any_text_is_retried_without_streaming() {
    // A held-back `<` and a tool call came first: neither was shown or may be acted on.
    let failed_stream = concat!(
        "event: response.output_text.delta\ndata: {\"delta\":\"<\"}\n\n",
        "event: response.function_call_arguments.delta\n",
        "data: {\"call_id\":\"call-1\",\"name\":\"fixture_tool\",\"delta\":\"{}\"}\n\n",
        "event: response.failed\n",
        "data: {\"response\":{\"error\":{\"code\":\"server_error\"}}}\n\n",
    );
    let failed = concat!(
        "event: response.failed\n",
        "data: {\"response\":{\"error\":{\"code\":\"server_error\"}}}\n\n",
    );
    let done = "event: response.output_text.delta\ndata: {\"delta\":\"done\"}\n\n";
    for (max_cost_usd, max_retries, last_model) in [
        (None, 1, "gpt-5.5"),
        (Some(0.05), 1, "gpt-5.5"),
        (Some(0.05), 0, "backup-model"),
    ] {
        let home = tempfile::tempdir().unwrap();
        let (result, shown, models) = codex_turn(
            home.path(),
            max_cost_usd,
            max_retries,
            &[failed_stream, failed, done],
        )
        .await;
        let result = result.unwrap();
        assert_eq!(
            result.messages.last().unwrap().content.as_deref(),
            Some("done")
        );
        assert_eq!(shown, "");
        assert_eq!(models, ["gpt-5.5", "gpt-5.5", last_model]);
        assert_budget_is_settled(home.path());
    }
}

#[tokio::test]
async fn a_response_that_fails_after_text_is_reported_and_not_sent_again() {
    // The error reads like a dropped connection, which is otherwise resent.
    let failed_stream = concat!(
        "event: response.output_text.delta\ndata: {\"delta\":\"Partial answer\"}\n\n",
        "event: response.failed\n",
        "data: {\"response\":{\"error\":{\"message\":\"upstream timeout\"}}}\n\n",
    );
    let home = tempfile::tempdir().unwrap();
    let (result, shown, models) = codex_turn(home.path(), Some(0.05), 1, &[failed_stream]).await;
    assert_eq!(
        result.unwrap_err().to_string(),
        r#"LLM API error: response failed: {"message":"upstream timeout"}"#
    );
    assert_eq!(shown, "Partial answer");
    assert_eq!(models, ["gpt-5.5"]);
    assert_budget_is_settled(home.path());
}

#[tokio::test]
async fn a_tool_call_cut_off_by_a_failed_response_is_asked_for_again() {
    let failed_stream = concat!(
        "event: response.output_text.delta\ndata: {\"delta\":\"Checking. \"}\n\n",
        "event: response.function_call_arguments.delta\n",
        "data: {\"call_id\":\"call-1\",\"name\":\"fixture_tool\",\"delta\":\"{}\"}\n\n",
        "event: response.failed\n",
        "data: {\"response\":{\"error\":{\"code\":\"server_error\"}}}\n\n",
    );
    let done = "event: response.output_text.delta\ndata: {\"delta\":\"done\"}\n\n";
    let home = tempfile::tempdir().unwrap();
    let (result, shown, models) =
        codex_turn(home.path(), Some(0.05), 1, &[failed_stream, done]).await;
    let messages = result.unwrap().messages;
    assert_eq!(messages.last().unwrap().content.as_deref(), Some("done"));
    assert!(messages.iter().all(|m| m.role != MessageRole::Tool));
    assert_eq!(shown, "Checking. done");
    assert_eq!(models, ["gpt-5.5", "gpt-5.5"]);
    assert_budget_is_settled(home.path());
}
