use super::*;

fn build_test_app(home: &std::path::Path) -> App {
    use clap::Parser;

    let config_dir = home.join("config");
    std::fs::create_dir_all(&config_dir).expect("create config dir");
    let cli = crate::cli::Cli::try_parse_from([
        "hermes",
        "-C",
        config_dir.to_str().expect("UTF-8 test configuration path"),
        "--ignore-user-config",
        "--ignore-rules",
    ])
    .expect("parse cli");
    tokio::runtime::Runtime::new()
        .expect("tokio runtime")
        .block_on(App::new(cli))
        .expect("build app")
}

#[test]
fn assistant_markdown_closes_unlabelled_fence_before_following_text() {
    if !crate::isolated_test_profile::enter(
        "tui::rendering_tests::assistant_markdown_closes_unlabelled_fence_before_following_text",
    ) {
        return;
    }
    std::env::set_var("HERMES_TUI_STRICT_DEFAULT_LANGUAGE", "off");
    let theme = Theme::default_theme();
    let content = "```\nfixture text\n```\n   \n##\n<tool_use>\nReport complete";
    let lines = render_assistant_markdown_lines(
        content,
        &theme.resolved_styles(),
        &theme.colors.to_ratatui_colors(),
        76,
    );
    assert_eq!(
        lines.iter().map(Line::to_string).collect::<Vec<_>>(),
        [
            "    ┌─ code",
            "    │ fixture text",
            "    └─ end code",
            "",
            "    ##",
            "    Report complete",
        ]
    );
}

#[test]
fn reformation_assistant_markdown_keeps_one_background_for_all_spans() {
    if !crate::isolated_test_profile::enter(
        "tui::rendering_tests::reformation_assistant_markdown_keeps_one_background_for_all_spans",
    ) {
        return;
    }
    std::env::set_var("HERMES_TUI_STRICT_DEFAULT_LANGUAGE", "off");
    let theme = crate::theme::reformation_theme();
    let styles = theme.resolved_styles();
    let colors = theme.colors.to_ratatui_colors();
    let content = "# 見出し\n- 箇条書き `code`\n> 引用\n```rust\nlet x = 1;\n```\n| a | b |\n|---|---|\n| 1 | 2 |\n本文 日本語 `code` です";
    let lines = render_assistant_markdown_lines(content, &styles, &colors, 76);
    assert!(lines.len() >= 6, "{lines:?}");
    let red = Color::Rgb(0x66, 0x02, 0x3C);
    for line in &lines {
        assert!(!line.spans.is_empty());
        for span in &line.spans {
            assert_eq!(
                span.style.bg,
                Some(red),
                "line {:?} span {:?}",
                line.to_string(),
                span.content
            );
        }
    }
    assert_eq!(styles.tool_call.bg, Some(Color::Rgb(0x23, 0x29, 0x7A)));
}

fn is_wide_continuation(row: &[ratatui::buffer::Cell], x: usize, tint: Color) -> bool {
    x > 0 && row[x - 1].bg == tint && UnicodeWidthStr::width(row[x - 1].symbol()) == 2
}

#[test]
fn reformation_blocks_fill_rows_including_wide_glyph_trailing_cells() {
    if !crate::isolated_test_profile::enter(
        "tui::rendering_tests::reformation_blocks_fill_rows_including_wide_glyph_trailing_cells",
    ) {
        return;
    }
    std::env::set_var("HERMES_TUI_STRICT_DEFAULT_LANGUAGE", "off");
    let mut app = build_test_app(&hermes_config::hermes_home());
    let assistant = hermes_core::Message::assistant_with_tool_calls(
        Some("日本語の説明と `code` と全角文字です。".to_string()),
        vec![hermes_core::ToolCall {
            id: "call-1".into(),
            function: hermes_core::FunctionCall {
                name: "read_file".into(),
                arguments: r#"{"path":"日本語.txt"}"#.into(),
            },
            extra_content: None,
        }],
    );
    app.messages = vec![hermes_core::Message::user("hi"), assistant];
    let theme = crate::theme::reformation_theme();
    let mut state = TuiState {
        activity_lane_open: false,
        ..TuiState::default()
    };
    let width = 60u16;
    let height = 20u16;
    let backend = ratatui::backend::TestBackend::new(width, height);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| render(frame, &app, &mut state, &theme))
        .unwrap();
    let cells = terminal.backend().buffer().content();
    let w = usize::from(width);
    let content_cols = 1..w - 2;
    let red = Color::Rgb(0x66, 0x02, 0x3C);
    let blue = Color::Rgb(0x23, 0x29, 0x7A);
    let mut red_rows = 0usize;
    let mut blue_rows = 0usize;
    for y in 1..usize::from(height) - 4 {
        let row = &cells[y * w..(y + 1) * w];
        let has_red = content_cols.clone().any(|x| row[x].bg == red);
        let has_blue = content_cols.clone().any(|x| row[x].bg == blue);
        if has_red {
            red_rows += 1;
            assert!(
                content_cols
                    .clone()
                    .all(|x| row[x].bg == red || is_wide_continuation(row, x, red)),
                "row {y} has background gaps: {:?}",
                content_cols
                    .clone()
                    .map(|x| (row[x].symbol(), row[x].bg))
                    .collect::<Vec<_>>()
            );
        }
        if has_blue {
            blue_rows += 1;
            assert!(
                content_cols
                    .clone()
                    .all(|x| row[x].bg == blue || is_wide_continuation(row, x, blue)),
                "row {y} has tool background gaps"
            );
        }
    }
    assert!(
        red_rows > 0 && blue_rows > 0,
        "red={red_rows} blue={blue_rows}"
    );
}

#[test]
fn rendering_accepts_a_zero_width_or_height() {
    if !crate::isolated_test_profile::enter(
        "tui::rendering_tests::rendering_accepts_a_zero_width_or_height",
    ) {
        return;
    }
    let app = build_test_app(&hermes_config::hermes_home());
    let theme = Theme::default_theme();
    let mut state = TuiState::default();
    for (width, height) in [(0, 20), (80, 0)] {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render(frame, &app, &mut state, &theme))
            .unwrap();
        assert!(terminal.backend().buffer().content().is_empty());
    }
}

#[test]
fn empty_conversation_renders_the_huguenot_cross_when_it_fits() {
    if !crate::isolated_test_profile::enter(
        "tui::rendering_tests::empty_conversation_renders_the_huguenot_cross_when_it_fits",
    ) {
        return;
    }
    let app = build_test_app(&hermes_config::hermes_home());
    let theme = Theme::default_theme();
    let mut state = TuiState::default();
    for (width, height, expected_large, expected_compact) in [
        (100, 34, true, false),
        (80, 24, false, true),
        (80, 12, false, false),
        (20, 24, false, false),
    ] {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render(frame, &app, &mut state, &theme))
            .unwrap();
        let output: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        for line in [r">#######################<", r"`~-.__\#/__.-~'"] {
            assert_eq!(output.contains(line), expected_large, "{width}x{height}");
        }
        for line in [r">###############<", r"`~-.#.-~'"] {
            assert_eq!(output.contains(line), expected_compact, "{width}x{height}");
        }
    }
}

#[test]
fn compact_activity_status_survives_a_taller_viewport() {
    if !crate::isolated_test_profile::enter(
        "tui::rendering_tests::compact_activity_status_survives_a_taller_viewport",
    ) {
        return;
    }
    let mut app = build_test_app(&hermes_config::hermes_home());
    app.messages = vec![hermes_core::Message::user(
        "Count the garden stock.\n".repeat(12),
    )];
    let theme = Theme::default_theme();
    let mut state = TuiState {
        activity_lane_open: true,
        activity_lane_mode: ActivityLaneMode::Cockpit,
        active_subagents_running: 3,
        auto_follow_transcript: false,
        background_jobs_running: 2,
        scroll_offset: 2,
        show_timestamps: true,
        view_density: ViewDensity::Compact,
        ..TuiState::default()
    };
    let width = 160;
    for (height, expected_offset) in [(12, 2), (32, 0)] {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render(frame, &app, &mut state, &theme))
            .unwrap();
        let cells = terminal.backend().buffer().content();
        let status: String = cells[cells.len() - usize::from(width)..]
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            status.contains(" | compact | ts:on | lane:on (cockpit) | bg:2"),
            "{status}"
        );
        assert!(status.replace(' ', "").contains("⛓:3"), "{status}");
        assert_eq!(state.scroll_offset, expected_offset);
    }
}

#[test]
fn wide_conversation_uses_full_width_with_scrollbar_at_right_edge() {
    if !crate::isolated_test_profile::enter(
        "tui::rendering_tests::wide_conversation_uses_full_width_with_scrollbar_at_right_edge",
    ) {
        return;
    }
    let mut app = build_test_app(&hermes_config::hermes_home());
    app.messages = vec![hermes_core::Message::user("wide ".repeat(400))];
    let theme = Theme::default_theme();
    let mut state = TuiState {
        activity_lane_open: false,
        ..TuiState::default()
    };
    let width = 140u16;
    let height = 12u16;
    let backend = ratatui::backend::TestBackend::new(width, height);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| render(frame, &app, &mut state, &theme))
        .unwrap();
    let cells = terminal.backend().buffer().content();
    let width_usize = usize::from(width);
    let scrollbar_col = width_usize - 2;
    assert!((1..usize::from(height)).any(|y| {
        let symbol = cells[y * width_usize + scrollbar_col].symbol();
        symbol == "█" || symbol == "│"
    }));
    assert!((1..usize::from(height)).any(|y| {
        cells[y * width_usize + 1..y * width_usize + scrollbar_col]
            .iter()
            .skip(80)
            .any(|cell| cell.symbol() != " ")
    }));
}

#[test]
fn status_shows_cached_credits_when_the_activity_lane_is_closed() {
    if !crate::isolated_test_profile::enter(
        "tui::rendering_tests::status_shows_cached_credits_when_the_activity_lane_is_closed",
    ) {
        return;
    }
    let app = build_test_app(&hermes_config::hermes_home());
    hermes_core::credits::capture_nous_credits_from_pairs([
        ("x-nous-credits-version", "1"),
        ("x-nous-credits-remaining-micros", "5000000"),
        ("x-nous-credits-subscription-micros", "5000000"),
        ("x-nous-credits-subscription-limit-micros", "10000000"),
        ("x-nous-credits-subscription-limit-usd", "10.00"),
        ("x-nous-credits-rollover-micros", "0"),
        ("x-nous-credits-purchased-micros", "0"),
        ("x-nous-credits-denominator-kind", "subscription_cap"),
        ("x-nous-credits-paid-access", "true"),
    ])
    .expect("capture fixture credits");
    let state = TuiState {
        activity_lane_open: false,
        ..TuiState::default()
    };
    let colors = Theme::default_theme().colors.to_ratatui_colors();
    let backend = ratatui::backend::TestBackend::new(160, 1);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            render_status(frame, &app, &state, area, &colors);
        })
        .unwrap();
    let status: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(status.contains(" | lane:off"), "{status}");
    assert!(
        status.contains("credits: 50% used - run /usage"),
        "{status}"
    );
}

#[test]
fn composer_draft_restores_unsent_text_and_can_be_cleared() {
    if !crate::isolated_test_profile::enter(
        "tui::rendering_tests::composer_draft_restores_unsent_text_and_can_be_cleared",
    ) {
        return;
    }
    let app = build_test_app(&hermes_config::hermes_home());
    let draft = "draft café";
    let mut state = TuiState {
        input: draft.to_string(),
        ..TuiState::default()
    };
    persist_tui_composer_draft(&app, &state);
    state.input.clear();
    assert!(restore_tui_composer_draft(&app, &mut state));
    assert_eq!(state.input, draft);
    assert_eq!(state.cursor_position, draft.len());
    assert_eq!(
        state.status_message,
        "Restored unsent composer draft for this session."
    );

    clear_tui_composer_draft(&app);
    state.input.clear();
    assert!(!restore_tui_composer_draft(&app, &mut state));
    assert!(state.input.is_empty());
}

#[test]
fn composer_draft_keeps_input_and_store_when_saved_data_is_invalid() {
    if !crate::isolated_test_profile::enter(
        "tui::rendering_tests::composer_draft_keeps_input_and_store_when_saved_data_is_invalid",
    ) {
        return;
    }
    let app = build_test_app(&hermes_config::hermes_home());
    let draft_path = app.state_root.join("composer-drafts.json");
    std::fs::create_dir_all(&app.state_root).unwrap();
    std::fs::write(&draft_path, "{").unwrap();
    let mut state = TuiState {
        input: "unsent text".to_string(),
        ..TuiState::default()
    };

    assert!(!restore_tui_composer_draft(&app, &mut state));
    assert_eq!(state.input, "unsent text");
    persist_tui_composer_draft(&app, &state);
    assert_eq!(std::fs::read_to_string(&draft_path).unwrap(), "{");
    clear_tui_composer_draft(&app);
    assert_eq!(std::fs::read_to_string(&draft_path).unwrap(), "{");
}
