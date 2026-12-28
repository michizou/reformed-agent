use super::{sent_len, split_telegram_markdown_v2, to_telegram_markdown_v2};

fn assert_splits(cases: &[(&str, usize, &[&str])]) {
    for (text, max_utf16, parts) in cases {
        assert_eq!(
            split_telegram_markdown_v2(text, *max_utf16),
            *parts,
            "{text:?} at {max_utf16}"
        );
    }
}

#[test]
fn text_that_fits_is_one_message() {
    assert_splits(&[("", 4, &[""]), ("....", 8, &["...."])]);
    for text in ["日".repeat(4096), "😀".repeat(2048), ".".repeat(2048)] {
        assert_eq!(split_telegram_markdown_v2(&text, 4096), [text]);
    }
}

#[test]
fn a_cut_is_made_at_a_line_end_then_a_gap_then_anywhere() {
    assert_splits(&[
        ("one two\nthree", 9, &["one two", "three"]),
        ("a..\nbcde", 5, &["a..", "bcde"]),
        ("...\n...\nab", 8, &["...", "...", "ab"]),
        ("a.b c.d..", 8, &["a.b ", "c.d.."]),
        ("a，b。cc", 5, &["a，b。", "cc"]),
        ("....", 7, &["...", "."]),
        ("..", 1, &[".", "."]),
    ]);
    assert_eq!(
        split_telegram_markdown_v2(&"😀".repeat(2049), 4096),
        ["😀".repeat(2048), "😀".to_string()]
    );
}

#[test]
fn a_message_that_shows_nothing_is_dropped() {
    assert_splits(&[
        ("\nabcdefgh", 5, &["abcde", "fgh"]),
        ("ab\n\n\n\n\n\n", 4, &["ab\n"]),
    ]);
}

#[test]
fn bold_text_and_links_stay_whole() {
    assert_splits(&[
        ("aa **b c** dd", 8, &["aa ", "**b c** ", "dd"]),
        ("aa **b c** dd", 12, &["aa **b c** ", "dd"]),
        (
            "aa [b c](http://x.y) d",
            20,
            &["aa ", "[b c](http://x.y) d"],
        ),
    ]);
}

#[test]
fn a_code_block_goes_on_in_the_next_message() {
    assert_splits(&[
        (
            "```py title\nab\ncd\nef\n```\nend",
            20,
            &["```py title\nab\ncd", "```py title\nef\n```", "end"],
        ),
        (
            "```py\nab cd ef gh ij\n```",
            18,
            &["```py\nab cd ", "```py\nef gh ij\n```"],
        ),
        // No message holds a code block without code.
        ("**a**\n```\nb\n```", 14, &["**a**", "```\nb\n```"]),
        (
            "text\n```\nabcdefghijkl\n```",
            14,
            &["text", "```\nabcdef", "```\nghijkl\n```"],
        ),
    ]);
}

#[test]
fn an_opening_line_that_is_too_long_is_cut_as_text() {
    let text = format!("```{}\nab", "x".repeat(20));
    let parts = split_telegram_markdown_v2(&text, 9);
    assert_eq!(parts.concat(), text);
    assert!(parts.iter().all(|part| sent_len(part) <= 9), "{parts:?}");
}

#[test]
fn a_long_reply_keeps_its_formatting_and_its_text() {
    let line = "**bold** (1.5) [link](https://example.org/a_b) `x_y`\n";
    let code = "    print(\"a.b\")\n";
    let text = format!("{}```python\n{}```", line.repeat(200), code.repeat(600));
    let parts = split_telegram_markdown_v2(&text, 4096);
    let sent: Vec<String> = parts
        .iter()
        .map(|part| to_telegram_markdown_v2(part))
        .collect();
    assert!(sent.iter().all(|text| text.encode_utf16().count() <= 4096));
    let count = |mark: &str| sent.iter().map(|t| t.matches(mark).count()).sum::<usize>();
    assert_eq!(
        count("*bold* \\(1\\.5\\) [link](https://example.org/a_b) `x_y`"),
        200
    );
    assert_eq!(count("    print(\"a.b\")"), 600);
    assert!(sent.iter().all(|text| text.matches("```").count() % 2 == 0));
}
