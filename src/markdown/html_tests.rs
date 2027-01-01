use super::*;

fn paragraph(block: &Block) -> &[TextSpan] {
    let Block::Paragraph { spans } = block else {
        panic!("expected a paragraph, got {block:?}");
    };
    spans
}

#[test]
fn disclosures_show_their_labels_and_bodies_on_the_original_lines() {
    let md = concat!(
        "\u{feff}# 开始\r\n\r\n  <DETAILS open>\r\n",
        "  <Summary title='1 > 0'><b>更新</b> &amp; 東京</Summary>\r\n",
        "  <p>说明<br/>두 번째 줄</p>\r\n</details>\r\n\r\n",
        "<details><summary>概要</summary> 行内正文 </details>\r\n\r\n",
        "<summary>单独的摘要</summary>\r\n更多内容\r\n\r\n尾声",
    );
    let (doc, lines) = parse_with_lines(md);
    assert_eq!(doc, parse(md));
    assert_eq!(lines, [1, 4, 5, 8, 8, 10, 11, 13]);
    assert_eq!(lines.len(), doc.stats.block_count);
    assert_eq!(doc.stats.heading_count, 1);
    for (block, (text, summary)) in doc.blocks[1..].iter().zip([
        ("更新 & 東京", true),
        ("说明\n두 번째 줄", false),
        ("概要", true),
        ("行内正文", false),
        ("单独的摘要", true),
        ("更多内容", false),
        ("尾声", false),
    ]) {
        let spans = paragraph(block);
        assert_eq!(plain_text(spans), text);
        assert_eq!(flatten_spans(spans).0, text);
        assert!(spans.iter().all(|s| s.bold == summary && !s.math));
    }
}

#[test]
fn disclosure_blocks_do_not_reparse_links_or_expose_comments_and_scripts() {
    let md = concat!(
        "<!--\n<summary>hidden</summary>\n<img src='hidden.png'>\n-->\n\n",
        "<script>\n<details>hidden</details>\n</script>\n\n",
        "<details><summary>文<!-- hidden -->字</summary>\n",
        "<!--\n<summary>hidden</summary>\n<img src='hidden.png'>\n-->\n",
        "<script>\n<summary>hidden</summary>\n</SCRIPT><style>hidden</style>\n",
        "<a href='javascript:alert(1)'>只读</a> <img src='remote' alt='图'>\n",
        "3 < 4 > 2 [literal](file.md) &lt;img&gt; &amp;lt;</details>\n\n",
        "<details-extra>\n<summary>hidden</summary>\n</details-extra>\n\n",
        "<summary>缺结束标签\n下一行\n\n正常",
    );
    let doc = parse(md);
    let expected = [
        "文字",
        "只读 图",
        "3 < 4 > 2 [literal](file.md) <img> &lt;",
        "缺结束标签",
        "下一行",
        "正常",
    ];
    assert_eq!(doc.blocks.len(), expected.len());
    for (i, (block, text)) in doc.blocks.iter().zip(expected).enumerate() {
        let spans = paragraph(block);
        assert_eq!(plain_text(spans), text);
        assert!(spans.iter().all(|s| s.link.is_none() && s.bold == (i == 0)));
    }
}

#[test]
fn blank_separated_markdown_images_lists_quotes_and_code_keep_their_native_blocks() {
    let md = concat!(
        "<details>\n<summary>检查</summary>\n\n",
        "- [x] [说明](docs.md)\n- [ ] 继续\n\n",
        "```html\n<summary><kbd>literal</kbd></summary>\n```\n\n",
        "![图](图.png)\n\n</details>\n\n",
        "> <details>\n> <summary>引用</summary>\n> 展开\n> </details>\n\n",
        "- [x] 任务\n  <details>\n  <summary>子项</summary>\n  </details>\n- [ ] 结束\n\n",
        "<details>\n<img src='Local.PNG' alt='图'>\n<hr>\n</details>",
    );
    let (doc, lines) = parse_with_lines(md);
    assert_eq!(doc, parse(md));
    assert_eq!(lines, [2, 4, 5, 7, 11, 16, 17, 20, 22, 24, 27, 28]);
    let b = &doc.blocks;
    assert!(
        matches!(&b[1], Block::ListItem { checked: Some(true), spans, .. } if spans[0].link.as_deref() == Some("docs.md"))
    );
    assert!(matches!(
        &b[2],
        Block::ListItem {
            checked: Some(false),
            ..
        }
    ));
    assert!(
        matches!(&b[3], Block::CodeBlock(data) if data.code.as_ref() == "<summary><kbd>literal</kbd></summary>")
    );
    assert!(matches!(&b[4], Block::Image(img) if img.alt.as_ref() == "图"));
    assert!(matches!(&b[5], Block::BlockQuote { spans, .. } if plain_text(spans) == "引用"));
    assert!(matches!(&b[6], Block::BlockQuote { spans, .. } if plain_text(spans) == "展开"));
    assert!(
        matches!(&b[7], Block::ListItem { checked: Some(true), spans, .. } if plain_text(spans) == "任务")
    );
    assert_eq!(plain_text(paragraph(&b[8])), "子项");
    assert!(matches!(
        &b[9],
        Block::ListItem {
            checked: Some(false),
            ..
        }
    ));
    assert!(matches!(&b[10], Block::Image(img) if img.url.as_ref() == "Local.PNG"));
    assert_eq!(b[11], Block::ThematicBreak);
}

#[test]
fn tab_indented_disclosures_retain_the_task_marker_line_without_stray_spaces() {
    let md = concat!(
        "- [x]\r\n  <details>\r\n\t<summary>已完成</summary>\r\n",
        "\t备注\r\n\t</details>\r\n- [ ] <kbd>下一项</kbd>",
    );
    let (doc, lines) = parse_with_lines(md);
    assert_eq!(lines, [1, 4, 6]);
    assert!(
        matches!(&doc.blocks[0], Block::ListItem { checked: Some(true), spans, .. } if plain_text(spans) == "已完成")
    );
    assert_eq!(plain_text(paragraph(&doc.blocks[1])), "备注");
    assert!(
        matches!(&doc.blocks[2], Block::ListItem { checked: Some(false), spans, .. } if spans[0].code && plain_text(spans) == "下一项")
    );
}

#[test]
fn nested_and_malformed_disclosures_make_progress_without_a_tag_stack() {
    let md = format!(
        "<details>{}<summary>中</summary>{}后</details>\n\n<details>尾{}\n\n正常",
        "<details>".repeat(4096),
        "</details>".repeat(4096),
        "<".repeat(4096),
    );
    let (doc, lines) = parse_with_lines(&md);
    assert_eq!(lines, [1, 1, 3, 5]);
    assert_eq!(plain_text(paragraph(&doc.blocks[0])), "中");
    assert_eq!(plain_text(paragraph(&doc.blocks[1])), "后");
    assert_eq!(
        plain_text(paragraph(&doc.blocks[2])),
        format!("尾{}", "<".repeat(4096))
    );
    assert_eq!(paragraph(&doc.blocks[3]), &[TextSpan::plain("正常")]);
}

#[test]
fn short_inline_pairs_share_display_selection_and_search_bytes() {
    let md = concat!(
        "[<KBD>Ctrl &amp; 右</kbd>](help.md) *<mark>重点</MARK>* ",
        "H<sub>2</sub>O x<sup>n+1</sup> <sup>2東京</sup> <sub>ABC</sub> ",
        "`<kbd>保留</kbd>` end",
    );
    let doc = parse(md);
    let spans = paragraph(&doc.blocks[0]);
    let (flat, runs) = flatten_spans(spans);
    assert_eq!(
        flat,
        "Ctrl & 右 重点 H₂O xⁿ⁺¹ 2東京 ABC <kbd>保留</kbd> end"
    );
    assert_eq!(plain_text(spans), flat);
    let mut offset = 0;
    for run in &runs {
        assert_eq!(run.start, offset);
        let part = &flat[run.range()];
        assert_eq!(run.code, matches!(part, "Ctrl & 右" | "<kbd>保留</kbd>"));
        assert_eq!(run.bold, part == "重点");
        assert_eq!(run.italic, part == "重点");
        assert_eq!(
            run.link.as_deref(),
            (part == "Ctrl & 右").then_some("help.md")
        );
        assert!(!run.math);
        offset = run.end;
    }
    assert_eq!(offset, flat.len());
    assert!(runs.iter().any(|run| run.code));
    assert!(runs.iter().any(|run| run.bold));
}

#[test]
fn malformed_or_oversized_inline_pairs_never_style_neighbors() {
    let long = "词".repeat(InlineHtmlLabel::MAX_BYTES);
    let md = format!(
        "前 <kbd>wrong</mark> plain <sup>123</sub> <mark>broken\nnext\n\n\
         after <kbd>{long}</kbd> tail <mark>open\n\n\
         | A | B |\n| - | - |\n| <kbd>unclosed | adjacent |\n\n\
         ![<sup>2</sup>](image.png)\n\n\
         after <!-- <kbd>hidden</kbd> --> <kbd>OK</kbd> end"
    );
    let doc = parse(&md);
    for (block, expected) in doc.blocks[..2].iter().zip([
        "前 wrong plain 123 broken next".to_string(),
        format!("after {long} tail open"),
    ]) {
        let spans = paragraph(block);
        assert_eq!(plain_text(spans), expected);
        assert!(spans.iter().all(|s| !s.bold && !s.code));
    }
    let Block::Table(table) = &doc.blocks[2] else {
        panic!("expected table")
    };
    assert_eq!(plain_text(&table.rows[0][0]), "unclosed");
    assert_eq!(plain_text(&table.rows[0][1]), "adjacent");
    assert!(table.rows[0].iter().flatten().all(|s| !s.code && !s.bold));
    assert!(matches!(&doc.blocks[3], Block::Image(img) if img.alt.as_ref() == "2"));
    let spans = paragraph(&doc.blocks[4]);
    assert_eq!(plain_text(spans), "after  OK end");
    assert!(spans.iter().all(|s| s.code == (s.text.as_ref() == "OK")));
}
