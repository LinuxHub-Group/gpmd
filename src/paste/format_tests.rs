use super::*;
use html::markdown;
use pulldown_cmark::{Event, Options, Parser, Tag};

fn cf_html(body: &str) -> Vec<u8> {
    let head = "Version:1.0\r\nStartHTML:aaaaaaaaaa\r\nEndHTML:bbbbbbbbbb\r\nStartFragment:cccccccccc\r\nEndFragment:dddddddddd\r\nSourceURL:https://ignored.test/資料\r\n";
    let before = "<html><body>不要 🙂 <!--StartFragment-->";
    let after = "<!--EndFragment-->nor this</body></html>";
    let first = head.len() + before.len();
    let last = first + body.len();
    let header = head
        .replace("aaaaaaaaaa", &format!("{:010}", head.len()))
        .replace("bbbbbbbbbb", &format!("{:010}", last + after.len()))
        .replace("cccccccccc", &format!("{first:010}"))
        .replace("dddddddddd", &format!("{last:010}"));
    format!("{header}{before}{body}{after}\0\0").into_bytes()
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[test]
fn cf_html_uses_utf8_byte_offsets_without_importing_context() {
    let body = "<h3>中文 🙂</h3>\r\n<p>κόσμε</p>";
    let bytes = cf_html(body);
    assert_eq!(fragment(&bytes), Some(body));
    assert_eq!(
        fragment(&bytes).and_then(markdown).unwrap(),
        "### 中文 🙂\n\nκόσμε"
    );
    let no_context =
        "Version:0.9\nStartHTML:-1\nEndHTML:-1\n<!--StartFragment-->body<!--EndFragment-->";
    assert_eq!(fragment(no_context.as_bytes()), Some("body"));
    assert_eq!(
        fragment(no_context.replace('\n', "\r").as_bytes()),
        Some("body")
    );
    assert_eq!(fragment(&cf_html(&"x".repeat(MAX_HTML_BYTES))), None);
}

#[test]
fn corrupt_offsets_do_not_fall_back_to_markers() {
    let data = String::from_utf8(cf_html("中文")).unwrap();
    let first = data.find("中文").unwrap();
    for (key, value) in [
        ("StartFragment:", 1),
        ("StartFragment:", first + 1), // middle of a codepoint
        ("StartFragment:", first + 8), // reversed
        ("EndFragment:", first),
        ("EndHTML:", first + 3),
        ("EndHTML:", data.len()),
        ("StartHTML:", first + 3),
    ] {
        let mut bad = data.clone();
        let from = bad.find(key).unwrap() + key.len();
        bad.replace_range(from..from + 10, &format!("{value:010}"));
        assert!(fragment(bad.as_bytes()).is_none(), "{key}{value}");
    }
    for bad in [
        data.replace("StartFragment:", "StartFragment:922337203685477580700"),
        data.replace("EndHTML:", "EndHTML:-2\r\nEndHTML:"),
        data.replace("EndFragment:", "Oops:"),
        data.replace("StartHTML:", "StartHTML:01\r\nStartHTML:"),
        data.replace("中文", "\0"),
    ] {
        assert!(fragment(bad.as_bytes()).is_none());
    }
    for len in 0..first {
        assert!(fragment(&data.as_bytes()[..len]).is_none());
    }
}

#[test]
fn preference_plain_bypass_and_no_heuristic_tsv() {
    let source = "a\tb\r\n1\t2\r\n";
    let raw = source.replace("\r\n", "\n");
    let preferred = Text::capture(false, |format, _| {
        assert_eq!(format, Format::Markdown);
        Some("\u{feff}# 原文\r\n\0".as_bytes().to_owned())
    });
    assert!(!preferred.needs_image());
    assert_eq!(preferred.resolve().unwrap(), "# 原文\n");
    let forced = Text::capture(true, |format, _| {
        assert_eq!(format, Format::Unicode);
        Some(wide(source))
    });
    assert_eq!(forced.resolve().unwrap(), raw);
    let ordinary = Text::capture(false, |format, _| {
        (format == Format::Unicode).then(|| wide(source))
    });
    assert_eq!(ordinary.resolve().unwrap(), raw);
    let rich = Text::capture(false, |format, _| match format {
        Format::Markdown => Some(vec![255]),
        Format::Html => Some(cf_html("<h2>Title</h2>")),
        Format::Unicode => Some(wide(source)),
        _ => panic!("unnecessary format: {format:?}"),
    });
    assert_eq!(rich.resolve().unwrap(), "## Title");
    let tsv = Text::capture(false, |format, _| match format {
        Format::Tsv => Some(source.as_bytes().to_vec()),
        Format::Unicode => Some(wide(source)),
        _ => None,
    });
    assert_eq!(tsv.resolve().unwrap(), table(source).unwrap());
    let html_only = Text::capture(false, |format, _| {
        (format == Format::Html).then(|| cf_html("<meta charset='utf-8'><b>HTML only</b>"))
    });
    assert_eq!(html_only.resolve().unwrap(), "**HTML only**");
    let image = Text::capture(false, |_, _| None);
    assert!(image.needs_image());
    assert!(image.resolve().is_none());
}

#[test]
fn encoding_and_empty_clipboard_boundaries() {
    let mut bytes = wide("汉字🙂\r\n");
    bytes.extend(wide("this is allocation padding"));
    assert_eq!(unicode(&bytes).unwrap(), "汉字🙂\n");
    assert_eq!(
        decode([vec![0xff, 0xfe], bytes].concat()).unwrap(),
        "汉字🙂\n"
    );
    assert_eq!(decode(wide("not UTF-8")), None);
    assert_eq!(unicode(&[1]), None);
    assert_eq!(unicode(&[0, 0xd8, 0, 0]), None);
    assert_eq!(decode(vec![0; 16]), None);
    assert_eq!(decode(vec![b'x'; MAX_EDITOR_BYTES + 1]), None);
    assert!(Text::capture(false, |_, _| Some(Vec::new()))
        .resolve()
        .is_none());
}

#[test]
fn headings_lists_quote_and_inline_styles() {
    let fragment = "<h1>One &amp; 二</h1><blockquote><p>A <b>bold</b> &lt; <i>it</i>.</p>\n<p>Two</p></blockquote><ol start='9'><li>foo</li><li>bar<ul><li>child</li></ul></li></ol>";
    let md = markdown(fragment).unwrap();
    assert_eq!(
        md,
        "# One \\& 二\n\n> A **bold** \\< *it*.\n> \n> Two\n\n9. foo\n10. bar\n    \n    - child"
    );
    let lists: Vec<_> = Parser::new(&md)
        .filter_map(|event| match event {
            Event::Start(Tag::List(n)) => Some(n),
            _ => None,
        })
        .collect();
    assert_eq!(lists, [Some(9), None]);
}

#[test]
fn code_preserves_tabs_entities_backticks_and_highlighting_spans() {
    let fragment = "<p>call <code>`foo` &amp; bar</code> then <code>  x  </code></p><pre><code>\r\n<span>int</span> main() {\r\n\tif (x &lt; 3 &amp;&amp; y) {<br>    puts(\"```\");\n\t}\n}\n</code></pre>";
    let md = markdown(fragment).unwrap();
    let mut inline = Vec::new();
    let mut block = String::new();
    let mut in_code = false;
    for event in Parser::new(&md) {
        match event {
            Event::Code(code) => inline.push(code.to_string()),
            Event::Start(Tag::CodeBlock(_)) => in_code = true,
            Event::Text(text) if in_code => block.push_str(&text),
            _ => (),
        }
    }
    assert_eq!(inline, ["`foo` & bar", "  x  "]);
    assert_eq!(
        block,
        "int main() {\n\tif (x < 3 && y) {\n    puts(\"```\");\n\t}\n}\n"
    );
    assert!(markdown("<code>first<br>second</code>").is_none());
    assert!(markdown("<pre>\t&nbsp;文</pre>").unwrap().contains("\t 文"));
}

#[test]
fn adjacent_code_spans_cannot_merge_and_expose_markdown() {
    for next in [
        "<code>`![x](file)</code>",
        "<span><code>`![x](file)</code></span>",
        "<a href='file:///x'><code>`![x](file)</code></a>",
    ] {
        let md = markdown(&format!("<code>first</code>{next}")).unwrap();
        let mut spans = Vec::new();
        for event in Parser::new(&md) {
            match event {
                Event::Code(text) => spans.push(text.to_string()),
                Event::Start(Tag::Image { .. } | Tag::Link { .. }) => panic!("{md}"),
                _ => (),
            }
        }
        assert_eq!(spans, ["first", "`![x](file)"]);
    }
}

#[test]
fn css_preformatted_source_falls_back_without_touching_indentation() {
    let source = "int main() {\n\treturn 0;\n}";
    let paste = Text::capture(false, |format, _| match format {
        Format::Html => Some(cf_html(&format!(
            "<div style='white-space: pre-wrap'>{source}</div>"
        ))),
        Format::Unicode => Some(wide(source)),
        _ => None,
    });
    assert_eq!(paste.resolve().as_deref(), Some(source));
}

#[test]
fn only_http_links_survive_and_literals_cannot_create_resources() {
    let html = "<style>body{background:url(file:///secret)}</style><script>if (x < 3) { '<b>bad</b>' }</script><p>![x](file:///secret) &lt;img&gt; !<a href='https://example.org/a(b)?x=1&amp;y=2' onclick='bad()'>[a]</a></p>";
    let md = markdown(html).unwrap();
    assert!(!md.contains("bad"));
    assert!(!md.contains("background"));
    let mut links = Vec::new();
    for event in Parser::new_ext(&md, Options::all()) {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => links.push(dest_url.to_string()),
            Event::Start(Tag::Image { .. }) | Event::Html(_) | Event::InlineHtml(_) => {
                panic!("{md}")
            }
            _ => (),
        }
    }
    assert_eq!(links, ["https://example.org/a%28b%29?x=1&y=2"]);
    for href in [
        "jAvAsCrIpT&#58;alert(1)",
        "file:///x",
        "//share/x",
        "../x",
        "data:,x",
        "https://a@evil.test/",
        "https://a&#10;bad/",
        "https://a\\evil",
    ] {
        assert_eq!(
            markdown(&format!("<a href='{href}'>label</a>")).as_deref(),
            Some("label"),
            "{href}"
        );
    }
}

#[test]
fn offline_windows_field_fixture_preserves_code_and_rejects_merged_cells() {
    let page = include_str!("../../docs/fixtures/clipboard.html");
    let convert = |name: &str| {
        let html = page
            .split_once(&format!("<!-- {name} -->"))
            .unwrap()
            .1
            .split_once(&format!("<!-- /{name} -->"))
            .unwrap()
            .0;
        let text = Text::capture(false, |format, _| match format {
            Format::Html => Some(cf_html(html)),
            Format::Utf8 => Some(b"plain fallback".to_vec()),
            _ => None,
        });
        text.resolve().unwrap()
    };
    let prose = convert("prose");
    assert!(prose.contains("### 电流采样 🙂"), "{prose}");
    assert!(
        prose.contains("[参考笔记](https://example.invalid/notes)"),
        "{prose}"
    );
    assert!(prose.contains("if (ready && raw < 4096) {\n\tTIM1_CCR4 = raw;\n    sample(raw);\n}"));
    let cells = convert("cells");
    assert!(cells.contains(r"A \| B"), "{cells}");
    assert!(cells.contains("| CH2 |  | 保留空列 |"), "{cells}");
    assert_eq!(convert("merged"), "plain fallback");
}

#[test]
fn excel_sections_empty_cells_and_bare_rows() {
    let head = "<tr><th>产品</th><th>B</th><th></th></tr>";
    let row = "<tr><td rowspan='1'><span>a|b</span></td><td>&nbsp;</td><td>[x](y)</td></tr>";
    let expected = "| 产品 | B |  |\n| --- | --- | --- |\n| a\\|b |  | \\[x\\](y) |";
    let sections = format!(
        "<TABLE style='x'><colgroup><col span=3></colgroup>\
        <thead>{head}</thead>\n<tbody>{row}</tbody></TABLE>"
    );
    for html in [format!("{head}\r\n {row}"), sections] {
        assert_eq!(markdown(&html).as_deref(), Some(expected));
    }
    let cells = Parser::new_ext(expected, Options::ENABLE_TABLES)
        .filter(|e| matches!(e, Event::Start(Tag::TableCell)))
        .count();
    assert_eq!(cells, 6);
}

#[test]
fn spreadsheet_values_round_trip_through_the_native_preview() {
    use mdview::markdown::{parse, plain_text, Block};
    for value in [
        r"C:\data\新建",
        r"A \| B",
        r"A | B",
        "🙂",
        "`x | y`",
        "$x$",
        "[adc](local.png)",
        "TIM1_CCR4",
        "&lt;",
        "-42.75",
        "",
    ] {
        let html = format!(
            "<table><tr><th>ADC</th><th>说明</th></tr><tr><td>{}</td><td>next</td></tr></table>",
            value.replace('&', "&amp;")
        );
        for md in [
            markdown(&html).unwrap(),
            table(&format!("ADC\t说明\r\n{value}\tnext\r\n")).unwrap(),
        ] {
            let doc = parse(&md);
            let [Block::Table(data)] = doc.blocks.as_slice() else {
                panic!("not a table: {md}");
            };
            assert_eq!(data.headers.len(), 2);
            assert_eq!(data.rows.len(), 1);
            assert_eq!(plain_text(&data.rows[0][0]), value, "{md}");
            assert_eq!(plain_text(&data.rows[0][1]), "next", "{md}");
        }
    }
}

#[test]
fn oversized_escaped_tsv_uses_only_the_plain_fallback() {
    let base = "A\tB\t温度\r\n|\t🙂\t";
    let room = MAX_TABLE_BYTES - table(base).unwrap().len();
    let exact = format!("{base}{}", "x".repeat(room));
    assert_eq!(table(&exact).unwrap().len(), MAX_TABLE_BYTES);
    assert!(table(&format!("{exact}x")).is_none());
    let tsv = format!("A\tB\n{}\tx", "|".repeat(MAX_TABLE_BYTES / 2));
    assert!(table(&tsv).is_none());
    let text = Text::capture(false, |format, _| match format {
        Format::Tsv => Some(tsv.as_bytes().to_vec()),
        Format::Unicode => Some(wide("plain")),
        _ => None,
    });
    assert_eq!(text.resolve().as_deref(), Some("plain"));
}

#[test]
fn unsupported_rich_data_falls_back_atomically_not_to_an_alternate_table() {
    let plain = "a\tb\n1\t2";
    let table = "<table><tr><th>A</th><th>B</th></tr><tr><td>X</td><td>Y</td></tr></table>";
    for bad in [
        table.replace("<td>X", "<td colspan='2'>X"),
        table.replace("<td>X", "<td ROWSPAN=0>X"),
        table.replace("<td>X", "<td rowspan=2>X"),
        table.replace("<td>X</td>", ""),
        table.replace('X', table),
        table.replace('X', "a<br>b"),
        "<h1>discard me</h1><img src='file:///secret'>".to_owned(),
        "<iframe src='https://example.org'></iframe>".to_owned(),
        "<pre><code>unterminated".to_owned(),
        "<p>hi</div>".to_owned(),
        "<svg><a href='x'>y</a></svg>".to_owned(),
        "<script>no text</script>".to_owned(),
    ] {
        let text = Text::capture(false, |format, _| match format {
            Format::Html => Some(cf_html(&bad)),
            Format::Tsv => panic!("must not consult alternate TSV"),
            Format::Utf8 => Some(plain.as_bytes().to_vec()),
            _ => None,
        });
        assert_eq!(text.resolve().as_deref(), Some(plain), "{bad}");
    }
}

#[test]
fn bounded_tokens_depth_output_and_cell_count() {
    let deep = format!("{}x{}", "<span>".repeat(33), "</span>".repeat(33));
    assert!(markdown(&deep).is_none());
    assert!(markdown(&format!("<p title='{}'>x</p>", "a".repeat(10_000))).is_none());
    let mut long = "文".repeat(4_000);
    long.push_str("&amp;雪");
    assert!(markdown(&long).unwrap().ends_with("\\&雪"));
    let row = "<tr><td></td><td></td></tr>";
    assert!(markdown(&row.repeat(5_000)).is_some());
    assert!(markdown(&row.repeat(5_001)).is_none());
    let quoted = format!(
        "{}<pre>{}</pre>{}",
        "<blockquote>".repeat(10),
        "x\n".repeat(60_000),
        "</blockquote>".repeat(10)
    );
    assert!(markdown(&quoted).is_none());
}

#[test]
fn screenshot_dib_decodes_as_the_original_pixel() {
    // BITMAPINFOHEADER, 1 × 1, one plane, 24-bit BI_RGB, BGR + row pad.
    let mut dib = vec![0; 40];
    dib[0] = 40;
    dib[4] = 1;
    dib[8] = 1;
    dib[12] = 1;
    dib[14] = 24;
    dib.extend_from_slice(&[30, 20, 10, 0]);
    let pixel = image::load_from_memory(&bmp(&dib).unwrap())
        .unwrap()
        .to_rgb8();
    assert_eq!(pixel.dimensions(), (1, 1));
    assert_eq!(pixel.into_raw(), [10, 20, 30]);
}

#[test]
fn dib_header_checked_offsets_bitfields_and_palette() {
    let mut dib = vec![0; 128];
    dib[0] = 40;
    dib[14] = 32;
    let offset =
        |bytes: &[u8]| bmp(bytes).map(|b| u32::from_le_bytes(b[10..14].try_into().unwrap()));
    assert_eq!(offset(&dib), Some(54));
    assert!(bmp(&dib[..39]).is_none());
    dib[16] = 3;
    assert_eq!(offset(&dib), Some(66));
    dib[0] = 124;
    assert_eq!(offset(&dib), Some(138));
    dib[0] = 40;
    dib[16] = 0;
    dib[14] = 4;
    assert_eq!(offset(&dib), Some(118));
    dib[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(bmp(&dib).is_none());
    dib[..4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(bmp(&dib).is_none());
}
