use std::borrow::Cow;

use oh_my_lint_lib_core::span::Span;

use super::{Document, Item, MetaBehavior, MetaCommand, has_meta, mask, parse};

fn item_span(item: Item<'_>) -> Span {
    match item {
        Item::Sql(span) | Item::CopyData(span) => span,
        Item::Meta(meta) => meta.span,
    }
}

fn assert_covers(source: &str) {
    let document = parse(source);
    let mut cursor = 0;
    for item in document.items {
        let span = item_span(item);
        assert_eq!(span.start, cursor, "gap or overlap at {cursor} in {source:?}");
        assert!(span.end >= span.start, "reversed span in {source:?}");
        assert!(source.get(span.start..span.end).is_some(), "span cuts UTF-8 in {source:?}");
        cursor = span.end;
    }
    assert_eq!(cursor, source.len(), "items must cover entire source {source:?}");
}

fn newlines(text: &str) -> Vec<usize> {
    text.bytes().enumerate().filter_map(|(index, byte)| (byte == b'\n').then_some(index)).collect()
}

#[test]
fn parses_ordinary_meta_inline_sql_and_gset() {
    let source = "\\set x 1\nselect 1 \\gset\n\\echo done\n";
    assert_covers(source);
    assert!(has_meta(source));
    let document = parse(source);
    let set_end = source.find('\n').unwrap();
    let gset_start = source.find("\\gset").unwrap();
    let gset_end = gset_start + "\\gset".len();
    let echo_start = source.find("\\echo").unwrap();
    let echo_end = echo_start + "\\echo done".len();
    assert_eq!(
        document.items,
        vec![
            Item::Meta(MetaCommand { span: Span::new(0, set_end), name: "set", behavior: MetaBehavior::Other }),
            Item::Sql(Span::new(set_end, gset_start)),
            Item::Meta(MetaCommand { span: Span::new(gset_start, gset_end), name: "gset", behavior: MetaBehavior::Send }),
            Item::Sql(Span::new(gset_end, echo_start)),
            Item::Meta(MetaCommand { span: Span::new(echo_start, echo_end), name: "echo", behavior: MetaBehavior::Other }),
            Item::Sql(Span::new(echo_end, source.len())),
        ]
    );
}

#[test]
fn separator_returns_to_inline_sql() {
    let source = r#"\echo "x" \\ SELECT 1;"#;
    assert_covers(source);
    assert!(has_meta(source));
    let separator = source.find(r"\\ SELECT").unwrap();
    let document = parse(source);
    assert_eq!(
        document.items,
        vec![
            Item::Meta(MetaCommand { span: Span::new(0, separator), name: "echo", behavior: MetaBehavior::Other }),
            Item::Meta(MetaCommand { span: Span::new(separator, separator + 2), name: "\\", behavior: MetaBehavior::Other }),
            Item::Sql(Span::new(separator + 2, source.len())),
        ]
    );
    assert_eq!(&source[separator..separator + 2], r"\\");
    assert_eq!(&source[separator + 2..], " SELECT 1;");

    let multiple = r#"\echo "thing" \echo "thing2""#;
    assert_covers(multiple);
    let document = parse(multiple);
    assert_eq!(document.items.len(), 2);
    assert!(document.items.iter().all(|item| matches!(item, Item::Meta(meta) if meta.name == "echo")));
}

#[test]
fn classifies_meta_behaviors() {
    const SEND: &[&str] = &["g", "gx", "gset", "gexec", "gdesc", "crosstabview", "watch", "parse", "sendpipeline"];
    const RESET: &[&str] = &["r", "reset"];
    const DISCARD: &[&str] = &["close_prepared", "startpipeline", "endpipeline", "syncpipeline", "flushrequest", "flush", "getresults"];
    const OTHER: &[&str] = &["set", "echo", "d", "i", "if", "endif", "unknown"];
    for (names, behavior) in [(SEND, MetaBehavior::Send), (RESET, MetaBehavior::Reset), (DISCARD, MetaBehavior::Discard), (OTHER, MetaBehavior::Other)] {
        for name in names {
            let source = format!("\\{name}\n");
            assert_covers(&source);
            let document = parse(&source);
            let Some(Item::Meta(meta)) = document.items.first() else {
                panic!("expected meta for {name:?}, got {:?}", document.items);
            };
            assert_eq!(meta.name, *name);
            assert_eq!(meta.behavior, behavior, "command {name}");
            assert_eq!(meta.span, Span::new(0, 1 + name.len()));
            let tail = document.items.get(1);
            assert_eq!(tail, Some(&Item::Sql(Span::new(1 + name.len(), source.len()))));
        }
    }
}

#[test]
fn meta_quotes_protect_backslashes() {
    let cases = [
        r#"\echo "a\\b" \\ SELECT 1;"#,
        r"\echo 'it\'s' \\ SELECT 1;",
        r"\echo 'it''s' \\ SELECT 1;",
        r"\echo `a\\b` \\ SELECT 1;",
    ];
    for source in cases {
        assert_covers(source);
        let separator = source.find(r"\\ SELECT").unwrap();
        let document = parse(source);
        assert_eq!(document.items.len(), 3, "{source:?}");
        let Item::Meta(first) = document.items[0] else {
            panic!("expected first meta in {source:?}");
        };
        assert_eq!(first.name, "echo", "{source:?}");
        assert_eq!(first.behavior, MetaBehavior::Other);
        assert_eq!(first.span, Span::new(0, separator), "{source:?}");
        let Item::Meta(separator_meta) = document.items[1] else {
            panic!("expected separator meta in {source:?}");
        };
        assert_eq!(separator_meta.name, "\\", "{source:?}");
        assert_eq!(separator_meta.behavior, MetaBehavior::Other);
        assert_eq!(separator_meta.span, Span::new(separator, separator + 2), "{source:?}");
        let Item::Sql(span) = document.items[2] else {
            panic!("expected sql after separator in {source:?}");
        };
        assert_eq!(span, Span::new(separator + 2, source.len()));
        assert_eq!(&source[span.start..span.end], " SELECT 1;");
    }
}

#[test]
fn backslashes_inside_sql_lexical_constructs_are_not_meta() {
    let cases = [
        r"SELECT 'a \g \\ b';",
        r"SELECT E'it\'s \\g';",
        r#"SELECT "a\b \\g" FROM t;"#,
        "SELECT 1; -- \\g\nSELECT 2;",
        "SELECT /* \\g /* \\g */ \\g */ 1;",
        r"SELECT $$ \g \\ $$;",
        r"SELECT $tag$ \g $tag$;",
    ];
    for source in cases {
        assert!(!has_meta(source), "unexpected meta in {source:?}");
        assert!(matches!(mask(source), Cow::Borrowed(_)), "unexpected mask in {source:?}");
        assert_eq!(parse(source).items, vec![Item::Sql(Span::new(0, source.len()))], "{source:?}");
        assert_covers(source);
    }
}

#[test]
fn copy_meta_from_stdin_collects_data() {
    let source = "\\copy mytable (a, b) FROM STDIN\n1\tfoo\n\\echo inside data\n\\.\nSELECT 1;\n";
    let header_end = source.find('\n').unwrap();
    let data_start = header_end + 1;
    let data_text = "1\tfoo\n\\echo inside data\n\\.\n";
    let data_end = data_start + data_text.len();
    assert_eq!(&source[..header_end], r"\copy mytable (a, b) FROM STDIN");
    assert_eq!(&source[data_start..data_end], data_text);
    assert_eq!(&source[data_end..], "SELECT 1;\n");
    let document = parse(source);
    assert_eq!(
        document.items,
        vec![
            Item::Meta(MetaCommand { span: Span::new(0, header_end), name: "copy", behavior: MetaBehavior::Other }),
            Item::Sql(Span::new(header_end, data_start)),
            Item::CopyData(Span::new(data_start, data_end)),
            Item::Sql(Span::new(data_end, source.len())),
        ]
    );
    assert_covers(source);
    assert!(has_meta(source));
    let masked = mask(source);
    assert!(matches!(masked, Cow::Owned(_)));
    assert_eq!(masked.len(), source.len());
    assert_eq!(&masked[data_end..], &source[data_end..]);
    assert!(masked[..header_end].bytes().all(|byte| byte == b' '));
    assert_eq!(masked.as_bytes()[header_end], b'\n');
    assert!(masked[data_start..data_end].bytes().all(|byte| byte == b' ' || byte == b'\n'));
    assert_eq!(newlines(masked.as_ref()), newlines(source));

    let uppercase = "\\copy table_name(col1, col2) FROM STDIN CSV;\n1\tfoo\n\\.\n";
    let newline = uppercase.find('\n').unwrap();
    let data_start = newline + 1;
    let document = parse(uppercase);
    assert_eq!(
        document.items,
        vec![
            Item::Meta(MetaCommand { span: Span::new(0, newline), name: "copy", behavior: MetaBehavior::Other }),
            Item::Sql(Span::new(newline, data_start)),
            Item::CopyData(Span::new(data_start, uppercase.len())),
        ]
    );
    assert_covers(uppercase);
}

#[test]
fn sql_copy_from_stdin_collects_data_and_masks_header() {
    let source = "COPY my_table (a, b) FROM STDIN;\n1\tfoo\n2\tbar\n\\.\nSELECT 1;\n";
    let header_end = source.find(';').unwrap() + 1;
    let data_start = header_end + 1;
    let data_text = "1\tfoo\n2\tbar\n\\.\n";
    let data_end = data_start + data_text.len();
    assert_eq!(&source[..header_end], "COPY my_table (a, b) FROM STDIN;");
    assert_eq!(&source[header_end..data_start], "\n");
    assert_eq!(&source[data_start..data_end], data_text);
    let document = parse(source);
    assert_eq!(
        document.items,
        vec![
            Item::Sql(Span::new(0, data_start)),
            Item::CopyData(Span::new(data_start, data_end)),
            Item::Sql(Span::new(data_end, source.len())),
        ]
    );
    assert!(!has_meta(source));
    assert_covers(source);
    let masked = mask(source);
    assert!(matches!(masked, Cow::Owned(_)));
    assert_eq!(masked.len(), source.len());
    assert_eq!(masked.as_bytes()[header_end], b'\n');
    assert!(masked[..header_end].bytes().all(|byte| byte == b' '));
    assert!(masked[data_start..data_end].bytes().all(|byte| byte == b' ' || byte == b'\n'));
    assert!(masked[data_start..data_end].contains('\n'));
    assert_eq!(&masked[data_end..], "SELECT 1;\n");
    assert_eq!(newlines(masked.as_ref()), newlines(source));
}

#[test]
fn sql_copy_header_may_span_lines_and_ignores_other_sources() {
    let source = "copy my_table(\n    col1,\n    col2\n)\nfrom stdin\nwith (format text);\n1\tfoo\n\\.\nSELECT 1;\n";
    let data_start = source.find("1\tfoo").unwrap();
    let data_end = source.find("SELECT 1;").unwrap();
    assert_eq!(&source[data_start..data_end], "1\tfoo\n\\.\n");
    let document = parse(source);
    assert_eq!(
        document.items,
        vec![
            Item::Sql(Span::new(0, data_start)),
            Item::CopyData(Span::new(data_start, data_end)),
            Item::Sql(Span::new(data_end, source.len())),
        ]
    );
    assert_covers(source);
    let masked = mask(source);
    assert_eq!(masked.len(), source.len());
    let header_end = source.find("with (format text);").unwrap() + "with (format text);".len();
    assert!(masked[..header_end].bytes().all(|byte| byte == b' ' || byte == b'\n'));
    assert!(masked[..header_end].contains('\n'));
    assert_eq!(&masked[data_end..], &source[data_end..]);

    for other in [
        "COPY t FROM '/tmp/x.csv';\nSELECT 1;\n",
        "COPY t FROM PROGRAM 'cat';\nSELECT 1;\n",
        "COPY (SELECT * FROM stdin) TO STDOUT;\nSELECT 1;\n",
    ] {
        assert!(!has_meta(other));
        assert!(matches!(mask(other), Cow::Borrowed(_)), "{other:?}");
        assert_eq!(parse(other).items, vec![Item::Sql(Span::new(0, other.len()))], "{other:?}");
        assert_covers(other);
    }
}

#[test]
fn copy_meta_multiline_parenthesized_block_is_one_command() {
    let source = "\\copy (\n    SELECT id, name\n    FROM mytable\n    WHERE active = true\n) TO '/tmp/out.csv' CSV HEADER;\nSELECT 1;\n";
    let meta_end = source.find(";\nSELECT").unwrap() + 1;
    assert_eq!(&source[meta_end..], "\nSELECT 1;\n");
    let document = parse(source);
    assert_eq!(
        document.items,
        vec![
            Item::Meta(MetaCommand { span: Span::new(0, meta_end), name: "copy", behavior: MetaBehavior::Other }),
            Item::Sql(Span::new(meta_end, source.len())),
        ]
    );
    let meta_text = &source[..meta_end];
    assert!(meta_text.starts_with("\\copy ("));
    assert!(meta_text.contains("\n    SELECT id, name\n"));
    assert!(meta_text.ends_with("CSV HEADER;"));
    assert!(!meta_text.ends_with('\n'));
    assert_covers(source);
    let masked = mask(source);
    assert_eq!(masked.len(), source.len());
    assert!(masked[..meta_end].bytes().all(|byte| byte == b' ' || byte == b'\n'));
    assert_eq!(&masked[meta_end..], &source[meta_end..]);
}

#[test]
fn mask_preserves_length_newlines_and_utf8_boundaries() {
    let source = "\\echo \"你好\"\nSELECT '世界' AS s;\n\\copy t FROM STDIN\n1\t行\n\\.\nSELECT 1;\n";
    assert_covers(source);
    let masked = mask(source);
    assert!(matches!(masked, Cow::Owned(_)));
    assert_eq!(masked.len(), source.len());
    assert_eq!(newlines(masked.as_ref()), newlines(source));
    assert!(masked.contains("SELECT '世界' AS s;"));
    let tail = source.find("SELECT 1;").unwrap();
    assert_eq!(&masked[tail..], &source[tail..]);
    let echo_end = source.find('\n').unwrap();
    assert!(masked[..echo_end].bytes().all(|byte| byte == b' '));

    let plain = "SELECT 1;\n";
    assert!(matches!(mask(plain), Cow::Borrowed(_)));
    assert_eq!(mask(plain), plain);

    let header_only = "COPY t FROM STDIN;";
    let masked_header = mask(header_only);
    assert_eq!(masked_header.len(), header_only.len());
    assert_eq!(masked_header.as_ref(), " ".repeat(header_only.len()).as_str());
    assert!(!has_meta(header_only));
}

#[test]
fn unclosed_constructs_terminate_at_end_of_input() {
    let all_sql = [
        "SELECT 'unterminated \\g\n\\echo later",
        "SELECT E'unterminated\\' \\g",
        "SELECT \"unterminated \\g",
        "SELECT 1; /* unclosed \\g",
        "SELECT 1; /* /* nested */ \\g",
        "SELECT $$ unclosed \\g",
        "SELECT $tag$ unclosed \\g",
        "SELECT 1; -- unclosed \\g",
    ];
    for source in all_sql {
        assert!(!has_meta(source), "unexpected meta in {source:?}");
        assert_eq!(parse(source).items, vec![Item::Sql(Span::new(0, source.len()))], "{source:?}");
        assert!(matches!(mask(source), Cow::Borrowed(_)), "{source:?}");
        assert_covers(source);
    }

    let meta = "\\echo \"unterminated\nSELECT 1;";
    let newline = meta.find('\n').unwrap();
    let document = parse(meta);
    assert_eq!(
        document.items,
        vec![
            Item::Meta(MetaCommand { span: Span::new(0, newline), name: "echo", behavior: MetaBehavior::Other }),
            Item::Sql(Span::new(newline, meta.len())),
        ]
    );
    assert_covers(meta);

    let copy = "\\copy (\nSELECT 1";
    let document = parse(copy);
    assert_eq!(document.items.len(), 1);
    let Item::Meta(command) = document.items[0] else {
        panic!("expected copy meta");
    };
    assert_eq!(command.name, "copy");
    assert_eq!(command.span, Span::new(0, copy.len()));
    assert_covers(copy);
}

#[test]
fn variables_and_conditionals_are_not_evaluated() {
    let source = "\\if :cond\nSELECT :var, :'quoted', :\"ident\";\n\\else\nSELECT 2;\n\\endif\n";
    assert_covers(source);
    let document = parse(source);
    let metas: Vec<_> = document
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Meta(meta) => Some((meta.name, meta.behavior)),
            _ => None,
        })
        .collect();
    assert_eq!(metas, vec![("if", MetaBehavior::Other), ("else", MetaBehavior::Other), ("endif", MetaBehavior::Other)]);
    let masked = mask(source);
    assert_eq!(masked.len(), source.len());
    assert!(masked.contains("SELECT :var, :'quoted', :\"ident\";"));
    assert!(masked.contains("SELECT 2;"));
    assert_eq!(newlines(masked.as_ref()), newlines(source));
}

#[test]
fn items_cover_empty_and_mixed_sources() {
    let empty = "";
    assert_eq!(parse(empty), Document::default());
    assert_covers(empty);
    assert!(!has_meta(empty));
    assert!(matches!(mask(empty), Cow::Borrowed(_)));
    assert_eq!(mask(empty), "");

    let samples = [
        "SELECT 1;\n",
        "\\echo hi\nSELECT 1;\n",
        "\\echo hi \\g\n",
        "SELECT 1\n\\gset\nSELECT 2;\n",
        "\\copy t FROM STDIN\n1\n\\.\nSELECT 1;\n",
        "SELECT 1; \\\\ SELECT 2;\n",
        "SELECT 'unterminated",
        "\\copy (\nSELECT 1\n",
    ];
    for source in samples {
        assert_covers(source);
    }
}
