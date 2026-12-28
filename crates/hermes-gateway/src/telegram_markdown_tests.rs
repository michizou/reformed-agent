use super::{escape_markdown, to_telegram_markdown_v2};

fn assert_converts(cases: &[(&str, &str)]) {
    for (markdown, telegram) in cases {
        assert_eq!(to_telegram_markdown_v2(markdown), *telegram, "{markdown:?}");
    }
}

#[test]
fn the_message_from_issue_1661_is_formatted() {
    let markdown = "**粗体** *斜体* ~~删除线~~ [link](https://example.org)\n> 引用\n\n```python\nprint(\"你好\")\n```";
    let telegram = "*粗体* _斜体_ ~删除线~ [link](https://example.org)\n>引用\n\n```python\nprint(\"你好\")\n```";
    assert_converts(&[(markdown, telegram)]);
}

#[test]
fn emphasis_may_nest_and_touch() {
    assert_converts(&[
        ("***both***", "_*both*_"),
        ("**a *b* c**", "*a _b_ c*"),
        ("*a **b** c*", "_a *b* c_"),
        ("***a* b**", "*_a_ b*"),
        ("***a** b*", "_*a* b_"),
        ("**a *b***", "*a _b_*"),
        ("**~~a~~**", "*~a~*"),
        ("****a****", "*a*"),
        ("**a****b**", "*a\\*\\*\\*\\*b*"),
        ("*a****b***", "_a*b*_"),
        ("**粗体：**文字", "*粗体：*文字"),
    ]);
}

#[test]
fn marks_that_do_not_pair_stay_text() {
    assert_converts(&[
        ("* item\n- item", "\\* item\n\\- item"),
        ("2 * 3 * 4", "2 \\* 3 \\* 4"),
        ("**2*3 = 6**", "*2\\*3 \\= 6*"),
        ("**rm *.tmp**", "*rm \\*\\.tmp*"),
        ("**open", "\\*\\*open"),
        ("***a*", "\\*\\*_a_"),
        ("*a ~~b* c~~", "_a \\~\\~b_ c\\~\\~"),
        ("**a\nb**", "\\*\\*a\nb\\*\\*"),
        ("~5 and ~6, ~~~x~~~", "\\~5 and \\~6, \\~\\~\\~x\\~\\~\\~"),
        ("****", "\\*\\*\\*\\*"),
        ("*a*b*c*", "_a_b_c_"),
    ]);
}

#[test]
fn underscores_are_text() {
    assert_converts(&[(
        "_a_ snake_case __init__.py",
        "\\_a\\_ snake\\_case \\_\\_init\\_\\_\\.py",
    )]);
}

#[test]
fn reserved_characters_are_escaped_and_other_text_is_not() {
    assert_converts(&[
        ("", ""),
        (
            "a\tb, 'c' & é \u{1f600}\u{1f600}",
            "a\tb, 'c' & é \u{1f600}\u{1f600}",
        ),
        (
            "[x] (y) + {z} | = 1.5!",
            "\\[x\\] \\(y\\) \\+ \\{z\\} \\| \\= 1\\.5\\!",
        ),
        ("a > b...", "a \\> b\\.\\.\\."),
        ("one\r\ntwo\r\n", "one\ntwo\n"),
    ]);
}

#[test]
fn a_backslash_escapes_marks_only() {
    assert_converts(&[
        ("\\*a\\* snake\\_case", "\\*a\\* snake\\_case"),
        ("C:\\Users\\.cargo", "C:\\\\Users\\\\\\.cargo"),
        ("\\\\*a", "\\\\\\*a"),
        ("end\\", "end\\\\"),
    ]);
}

#[test]
fn headings_are_bold() {
    assert_converts(&[
        ("# Title", "*Title*"),
        ("  ###### Six #1 ", "*Six \\#1*"),
        ("## **Bold** and *slanted* `x`", "*Bold and _slanted_ `x`*"),
        ("####### seven", "\\#\\#\\#\\#\\#\\#\\# seven"),
        ("#tag", "\\#tag"),
        ("# ", "\\# "),
    ]);
}

#[test]
fn quotes_keep_their_layout() {
    assert_converts(&[
        ("> a\n>\n> - b\n>   - **c**", ">a\n>\n>\\- b\n>  \\- *c*"),
        (">> nested", ">nested"),
        ("> > nested", ">nested"),
        ("  > indented", ">indented"),
        (">  > odd", "> \\> odd"),
        ("> ## Title", ">*Title*"),
    ]);
}

#[test]
fn code_spans_keep_their_content() {
    assert_converts(&[
        ("`a_b` c.d", "`a_b` c\\.d"),
        ("`C:\\x` and ``a`b``", "`C:\\\\x` and `a\\`b`"),
        ("`` `x` ``", "`\\`x\\``"),
        ("` `", "` `"),
        ("` a`", "` a`"),
        ("```x```", "`x`"),
        ("**use `*` here**", "*use `*` here*"),
        ("it`s 1.5", "it\\`s 1\\.5"),
        ("``a` b", "\\`\\`a\\` b"),
        ("`a\nb`", "\\`a\nb\\`"),
    ]);
}

#[test]
fn code_blocks_keep_their_content() {
    assert_converts(&[
        ("```\na`b_c \\ **d**\n```", "```\na\\`b_c \\\\ **d**\n```"),
        (
            "```rust title=x\nfn a() {}\n```\n*b*",
            "```rust\nfn a() {}\n```\n_b_",
        ),
        ("~~~~sh\n~~~\n```\n~~~~", "```sh\n~~~\n\\`\\`\\`\n```"),
        ("````md\n```\n````` ", "```md\n\\`\\`\\`\n```"),
        ("```a`b\n*c*", "\\`\\`\\`a\\`b\n_c_"),
        ("```\r\na\r\n```\r\n", "```\na\n```\n"),
    ]);
}

#[test]
fn a_code_block_in_a_list_loses_its_shared_indentation() {
    assert_converts(&[(
        "- a\n  ```\n  if x:\n      y\n z\n  ```",
        "\\- a\n```\nif x:\n    y\nz\n```",
    )]);
}

#[test]
fn an_open_code_block_is_closed() {
    assert_converts(&[("a\n```sh\nls", "a\n```sh\nls\n```"), ("```", "```\n```")]);
}

#[test]
fn links_open_or_stay_as_written() {
    assert_converts(&[
        ("[a.b](https://x.y/z_1)", "[a\\.b](https://x.y/z_1)"),
        ("[**a** b](http://x.y)", "[*a* b](http://x.y)"),
        ("**[a **b** c](http://x.y)**", "*[a b c](http://x.y)*"),
        ("[a](https://x.y/w_(y)\\z)", "[a](https://x.y/w_(y\\)\\\\z)"),
        (
            "[a](<https://x.y/z>) [b](tg://user?id=1)",
            "[a](https://x.y/z) [b](tg://user?id=1)",
        ),
        (
            "[a](HTTPS://x.y/z) [b](TG://user?id=1)",
            "[a](HTTPS://x.y/z) [b](TG://user?id=1)",
        ),
        ("[a](https://x.y \"title\")", "[a](https://x.y)"),
        ("[a](https://x.y z)", "\\[a\\]\\(https://x\\.y z\\)"),
        ("[a](https://)", "\\[a\\]\\(https://\\)"),
        ("[a](tg://)", "\\[a\\]\\(tg://\\)"),
        ("[a](src/main.rs)", "\\[a\\]\\(src/main\\.rs\\)"),
        ("[](https://x.y)", "[https://x\\.y](https://x.y)"),
        ("![pic](https://x.y/z.png)!", "[pic](https://x.y/z.png)\\!"),
        ("![pic](y.png)", "\\!\\[pic\\]\\(y\\.png\\)"),
        ("[a [b] \\] c](http://x.y)", "[a \\[b\\] \\] c](http://x.y)"),
        (
            "[a [b](http://y.z)](http://x.y)",
            "[a \\[b\\]\\(http://y\\.z\\)](http://x.y)",
        ),
        ("[a] (http://x.y) [b", "\\[a\\] \\(http://x\\.y\\) \\[b"),
        ("[a](http://x.y", "\\[a\\]\\(http://x\\.y"),
    ]);
}

#[test]
fn a_link_whose_host_telegram_drops_shows_its_address() {
    let signed_in = "user:a.b@";
    for target in [
        "http://localhost:3000",
        "HTTPS://nas",
        "http://nas:5000/a.b",
        "http://nas?a.b",
        "http://nas#a.b",
        "http://user.name@nas",
        &format!("http://{signed_in}nas:1"),
        "http://[::1",
        "http://[::1]a",
        "http://[nas]:80",
        "http://::1",
    ] {
        let shown = to_telegram_markdown_v2(&format!("[open it]({target})"));
        assert_eq!(shown.replace('\\', ""), format!("[open it]({target})"));
        assert!(shown.starts_with("\\[open it\\]\\("), "{shown}");
    }
    for target in [
        "http://127.0.0.1:3000",
        "http://nas.local:5000/a",
        &format!("http://{signed_in}nas.local"),
        "http://[::1]:3000",
        "https://[2001:db8::1]/a",
        "http://user@[::1]",
        "tg://settings",
    ] {
        let link = format!("[open it]({target})");
        assert_eq!(to_telegram_markdown_v2(&link), link);
    }
}

#[test]
fn escaped_text_is_shown_exactly() {
    let text = "# **a** _b_ ~~c~~ `d` [e](https://x.y) \\*f\n> g\n~~~\n![h](https://y.z) \\\\ \\";
    let shown: String = to_telegram_markdown_v2(&escape_markdown(text));
    let mut unescaped = String::new();
    let mut chars = shown.chars();
    while let Some(c) = chars.next() {
        unescaped.push(if c == '\\' { chars.next().unwrap() } else { c });
    }
    assert_eq!(unescaped, text);
    assert_eq!(escape_markdown("plain (text) 1.5!"), "plain (text) 1.5!");
}

#[test]
fn runs_of_three_marks_pair_as_in_common_mark() {
    assert_converts(&[
        ("*a**", "_a_\\*"),
        ("**a***b***", "*a*_b_\\*\\*"),
        ("*a **b***", "_a *b*_"),
        ("**a *b***", "*a _b_*"),
        ("**a *b *c***", "\\*_a b c_"),
    ]);
}

#[test]
fn a_command_approval_request_stays_exact() {
    let command = "rm -rf ./build_*.tmp && git reset --hard HEAD~1 | tee [x](y) #!\n> **a** ~~b~~\n# *c*\n  - d";
    let others = r#"{"workdir":"/srv/a_b","glob":"**/*.log"}"#;
    assert_eq!(
        to_telegram_markdown_v2(&format!(
            "Approval needed to run this command once.\nCommand:\n```\n{command}\n```\nOther parameters:\n```\n{others}\n```\nReply /approve to run it once, or /deny."
        )),
        format!(
            "Approval needed to run this command once\\.\nCommand:\n```\n{command}\n```\nOther parameters:\n```\n{others}\n```\nReply /approve to run it once, or /deny\\."
        )
    );
}

#[test]
fn tilde_fence_allows_backticks_in_info_string_and_unmatched_brackets_stay_linear() {
    assert_eq!(
        to_telegram_markdown_v2("~~~text`tag\n*raw*\n~~~"),
        "```text\\`tag\n*raw*\n```"
    );
    assert_eq!(
        to_telegram_markdown_v2("```a`b\n*italic*"),
        "\\`\\`\\`a\\`b\n_italic_"
    );
    let brackets = "[".repeat(4096);
    assert_eq!(to_telegram_markdown_v2(&brackets), "\\[".repeat(4096));
}
