use naoi_md::{
    AlertKind, Block, DateSource, DiffChangeKind, ExtractContext, FrontMatterEdits,
    FrontMatterFormat, GutterHunkKind, Inline, InlineDiffKind, LineEnding, TableAlignment,
    TitleSource, compute_gutter_diff, diff_paragraphs, export_html, export_rich_html, extract_meta,
    extract_meta_from_doc, parse_document, revert_hunk, scaffold_new_article,
    scaffold_new_article_with_filenames, split_front_matter, update_front_matter,
};

#[test]
fn round_trip_byte_for_byte_yaml_with_comments_and_quotes() {
    let doc = "\
---
# Article header comment
title: 'Single Quoted: Title' # keep inline comment
date: \"2026-12-04 08:30:00\"
tags:
  - rust
  - 'gpui-kit'
categories: [Tech, Notes]
author: IcyBlue
custom_flag: true
draft: false

# trailing comment
---

# Body Heading

Paragraph with *italic* and **bold** text.
";

    let no_edits = FrontMatterEdits::default();
    let out = update_front_matter(doc, &no_edits).expect("no-op update should succeed");
    assert_eq!(out, doc);

    // Even passing identical values must leave every byte untouched.
    let same_edits = FrontMatterEdits {
        title: Some("Single Quoted: Title".to_string()),
        date: Some("2026-12-04 08:30:00".to_string()),
        tags: Some(vec!["rust".to_string(), "gpui-kit".to_string()]),
        categories: Some(vec!["Tech".to_string(), "Notes".to_string()]),
        draft: Some(false),
        ..Default::default()
    };
    let out_same = update_front_matter(doc, &same_edits).expect("same-value update should succeed");
    assert_eq!(out_same, doc);
}

#[test]
fn round_trip_byte_for_byte_yaml_missing_opening_fence() {
    let doc = "\
title: Hexo Style Post
date: 2026-12-04 09:00:00
tags: [hexo, rust]
---
Body starts immediately here.
";
    let span = split_front_matter(doc).expect("should detect implicit-opening YAML");
    assert_eq!(span.format, FrontMatterFormat::Yaml);
    assert!(span.implicit_opening);

    let meta = extract_meta_from_doc(doc);
    assert_eq!(meta.title.as_deref(), Some("Hexo Style Post"));
    assert_eq!(meta.date.as_deref(), Some("2026-12-04 09:00:00"));
    assert_eq!(meta.tags, vec!["hexo", "rust"]);

    let out = update_front_matter(doc, &FrontMatterEdits::default()).expect("round-trip");
    assert_eq!(out, doc);
}

#[test]
fn round_trip_byte_for_byte_toml_with_comments_and_crlf() {
    let doc = concat!(
        "+++\r\n",
        "# Header comment\r\n",
        "title = 'Warm Paper Notes' # inline note\r\n",
        "date = 2026-12-04\r\n",
        "tags = ['writing', 'markdown']\r\n",
        "draft = true\r\n",
        "\r\n",
        "[extra]\r\n",
        "toc = true\r\n",
        "+++\r\n",
        "\r\n",
        "Body with CRLF.\r\n",
    );

    let span = split_front_matter(doc).expect("should detect TOML FM");
    assert_eq!(span.format, FrontMatterFormat::Toml);
    assert_eq!(span.line_ending, LineEnding::Crlf);

    let out = update_front_matter(doc, &FrontMatterEdits::default()).expect("round-trip");
    assert_eq!(out, doc);
}

#[test]
fn round_trip_byte_for_byte_json_and_no_frontmatter() {
    let json_doc = "{\n  \"title\": \"JSON Post\",\n  \"date\": \"2026-12-04\",\n  \"tags\": [\"a\", \"b\"],\n  \"custom\": 42\n}\n\n# JSON Body\n";
    let span = split_front_matter(json_doc).expect("should detect JSON FM");
    assert_eq!(span.format, FrontMatterFormat::Json);
    assert_eq!(
        update_front_matter(json_doc, &FrontMatterEdits::default()).unwrap(),
        json_doc
    );

    let plain_doc = "# Plain Markdown\n\nNo front matter here.\n";
    assert!(split_front_matter(plain_doc).is_none());
    assert_eq!(
        update_front_matter(plain_doc, &FrontMatterEdits::default()).unwrap(),
        plain_doc
    );

    // A thematic break with no closing delimiter must not be misread as Front Matter.
    let rule_doc = "---\n\nParagraph after rule.\n";
    assert!(split_front_matter(rule_doc).is_none());
    assert_eq!(
        update_front_matter(rule_doc, &FrontMatterEdits::default()).unwrap(),
        rule_doc
    );

    // Prose containing a colon before a thematic break must not be misread as Hexo FM.
    let prose_colon = "Note: this is a regular paragraph.\nPlain second line.\n---\nNext section.\n";
    assert!(split_front_matter(prose_colon).is_none());
}

#[test]
fn surgical_edit_yaml_preserves_untouched_keys_comments_quotes_and_body() {
    let doc = "\
---
# Top comment
title: 'Original Title' # keep this comment
date: \"2026-12-01\"
tags:
  - 'alpha'
  - 'beta'

# Keep blank line and comment above extra
author: IcyBlue
draft: false
---

# Body Heading

Body text *must* stay byte-for-byte identical.
";
    let body_marker = "\n# Body Heading\n";
    let body_pos = doc.find(body_marker).unwrap();
    let original_body = &doc[body_pos..];

    let edited = update_front_matter(
        doc,
        &FrontMatterEdits {
            draft: Some(true),
            title: Some("Updated Title".to_string()),
            ..Default::default()
        },
    )
    .expect("surgical YAML update");

    assert!(edited.contains("# Top comment"));
    assert!(edited.contains("title: 'Updated Title' # keep this comment"));
    assert!(edited.contains("date: \"2026-12-01\""));
    assert!(edited.contains("tags:\n  - 'alpha'\n  - 'beta'"));
    assert!(edited.contains("# Keep blank line and comment above extra"));
    assert!(edited.contains("author: IcyBlue"));
    assert!(edited.contains("draft: true"));
    assert!(edited.ends_with(original_body));
}

#[test]
fn surgical_edit_yaml_block_and_flow_lists_and_append() {
    let doc = "\
---
title: List Edit Test
tags: # list comment
  - 'one'
  - 'two'

# comment after tags
categories: [Dev, Notes]
---
Body stays untouched.
";
    // Update block tags preserving indentation, single quotes, and surrounding comments.
    let updated_tags = update_front_matter(
        doc,
        &FrontMatterEdits {
            tags: Some(vec!["rust".to_string(), "naoi".to_string()]),
            draft: Some(true),
            ..Default::default()
        },
    )
    .expect("update tags and append draft");

    let expected = "\
---
title: List Edit Test
tags: # list comment
  - 'rust'
  - 'naoi'

# comment after tags
categories: [Dev, Notes]
draft: true
---
Body stays untouched.
";
    assert_eq!(updated_tags, expected);

    // Emptying a block sequence puts `[]` on the key line and preserves comments.
    let cleared = update_front_matter(
        doc,
        &FrontMatterEdits {
            tags: Some(Vec::new()),
            ..Default::default()
        },
    )
    .expect("clear block tags");
    assert!(cleared.contains("tags: [] # list comment\n"));
    assert!(cleared.contains("# comment after tags"));
    assert!(cleared.ends_with("Body stays untouched.\n"));
}

#[test]
fn surgical_edit_yaml_missing_opening_fence_and_no_fm_prepend() {
    let hexo = "title: Old\ndate: 2026-12-04\n---\nBody\n";
    let updated = update_front_matter(
        hexo,
        &FrontMatterEdits {
            title: Some("New".to_string()),
            draft: Some(true),
            ..Default::default()
        },
    )
    .expect("update implicit YAML");
    assert_eq!(
        updated,
        "title: New\ndate: 2026-12-04\ndraft: true\n---\nBody\n"
    );

    let no_fm = "# Heading\n\nBody text.\n";
    let prepended = update_front_matter(
        no_fm,
        &FrontMatterEdits {
            title: Some("Added Title".to_string()),
            draft: Some(true),
            ..Default::default()
        },
    )
    .expect("prepend YAML FM");
    assert_eq!(
        prepended,
        "---\ntitle: Added Title\ndraft: true\n---\n# Heading\n\nBody text.\n"
    );
}

#[test]
fn surgical_edit_toml_and_json_preserve_comments_order_and_body() {
    let toml_doc = concat!(
        "+++\r\n",
        "# Keep comment\r\n",
        "title = 'Old TOML' # inline\r\n",
        "date = 2026-12-01\r\n",
        "tags = ['a', 'b']\r\n",
        "\r\n",
        "[extra]\r\n",
        "pin = true\r\n",
        "+++\r\n",
        "Body untouched.\r\n",
    );

    let updated_toml = update_front_matter(
        toml_doc,
        &FrontMatterEdits {
            title: Some("New TOML".to_string()),
            draft: Some(true),
            ..Default::default()
        },
    )
    .expect("surgical TOML update");

    let expected_toml = concat!(
        "+++\r\n",
        "# Keep comment\r\n",
        "title = 'New TOML' # inline\r\n",
        "date = 2026-12-01\r\n",
        "tags = ['a', 'b']\r\n",
        "draft = true\r\n",
        "\r\n",
        "[extra]\r\n",
        "pin = true\r\n",
        "+++\r\n",
        "Body untouched.\r\n",
    );
    assert_eq!(updated_toml, expected_toml);

    let json_doc = "{\n  \"title\": \"Old JSON\",\n  \"tags\": [\"x\"],\n  \"custom\": \"keep\"\n}\n\nJSON body.\n";
    let updated_json = update_front_matter(
        json_doc,
        &FrontMatterEdits {
            title: Some("New JSON".to_string()),
            draft: Some(true),
            ..Default::default()
        },
    )
    .expect("surgical JSON update");

    let expected_json = "{\n  \"title\": \"New JSON\",\n  \"tags\": [\"x\"],\n  \"custom\": \"keep\",\n  \"draft\": true\n}\n\nJSON body.\n";
    assert_eq!(updated_json, expected_json);
}

#[test]
fn frontmatter_aliases_fallbacks_and_edge_cases() {
    // 1. `published` as date string vs bool
    let pub_date_doc = "---\npublished: 2026-11-15\n---\n# Fallback H1\n";
    let meta1 = extract_meta_from_doc(pub_date_doc);
    assert_eq!(meta1.date.as_deref(), Some("2026-11-15"));
    assert_eq!(meta1.date_source, Some(DateSource::FrontMatter));
    assert!(!meta1.draft);
    assert_eq!(meta1.title.as_deref(), Some("Fallback H1"));
    assert_eq!(meta1.title_source, Some(TitleSource::Heading));

    let pub_bool_doc = "---\npublished: false\nkeywords: rust, gpui, editor\ncategory: [[Tech, Rust], [Notes]]\nlastmod: 2026-12-04\nauthor: Alice\n---\nBody without H1.\n";
    let meta2 = extract_meta(
        pub_bool_doc,
        &ExtractContext {
            file_name: Some("2026-10-01-my-post.md"),
            modified_time: Some("2026-12-03 10:00:00"),
        },
    );
    assert!(meta2.draft);
    assert_eq!(meta2.title.as_deref(), Some("2026-10-01-my-post"));
    assert_eq!(meta2.title_source, Some(TitleSource::Filename));
    assert_eq!(meta2.date.as_deref(), Some("2026-10-01"));
    assert_eq!(meta2.date_source, Some(DateSource::Filename));
    assert_eq!(meta2.updated.as_deref(), Some("2026-12-04"));
    assert_eq!(meta2.tags, vec!["rust", "gpui", "editor"]);
    assert_eq!(meta2.categories, vec!["Tech", "Rust", "Notes"]);
    assert_eq!(
        meta2.extra_fields,
        vec![("author".to_string(), "Alice".to_string())]
    );

    // 2. ModifiedTime fallback when neither FM date nor filename date exists
    let plain_doc = "Just text without heading.";
    let meta3 = extract_meta(
        plain_doc,
        &ExtractContext {
            file_name: Some("notes.md"),
            modified_time: Some("2026-12-04 12:00:00"),
        },
    );
    assert_eq!(meta3.title.as_deref(), Some("notes"));
    assert_eq!(meta3.title_source, Some(TitleSource::Filename));
    assert_eq!(meta3.date.as_deref(), Some("2026-12-04 12:00:00"));
    assert_eq!(meta3.date_source, Some(DateSource::ModifiedTime));

    // 3. Toggling draft when Front Matter uses `published: false`
    let toggled = update_front_matter(
        "---\npublished: false\n---\nBody\n",
        &FrontMatterEdits {
            draft: Some(false),
            ..Default::default()
        },
    )
    .expect("toggle published bool");
    assert_eq!(toggled, "---\npublished: true\n---\nBody\n");
}

#[test]
fn scaffold_new_article_from_recent_and_empty() {
    let empty_draft = scaffold_new_article(&[], "冬天的热可可", "2026-12-04 15:00:00");
    assert_eq!(empty_draft.format, FrontMatterFormat::Yaml);
    assert_eq!(empty_draft.filename, "2026-12-04-冬天的热可可.md");
    let empty_meta = extract_meta_from_doc(&empty_draft.content);
    assert_eq!(empty_meta.title.as_deref(), Some("冬天的热可可"));
    assert_eq!(empty_meta.date.as_deref(), Some("2026-12-04 15:00:00"));
    assert!(empty_meta.tags.is_empty());
    assert!(empty_meta.draft);

    let recent_toml = "\
+++
title = \"Previous Post\"
pubDate = \"2026-11-28\"
tags = [\"old\"]
categories = [\"Life\"]
author = \"IcyBlue\"
published = true
+++
Old body.
";
    let draft = scaffold_new_article_with_filenames(
        &[(recent_toml, Some("previous-post.md"))],
        "New / Article: Part 1",
        "2026-12-04 16:20:00",
    );
    assert_eq!(draft.format, FrontMatterFormat::Toml);
    assert_eq!(draft.filename, "New-Article-Part-1.md");
    let meta = extract_meta_from_doc(&draft.content);
    assert_eq!(meta.title.as_deref(), Some("New / Article: Part 1"));
    assert_eq!(meta.date.as_deref(), Some("2026-12-04"));
    assert!(meta.tags.is_empty());
    assert!(meta.categories.is_empty());
    assert!(meta.draft);
    assert_eq!(
        meta.extra_fields,
        vec![("author".to_string(), "IcyBlue".to_string())]
    );
}

#[test]
fn parser_covers_alerts_tables_tasks_footnotes_math_inlines_and_offsets() {
    let doc = "\
---
title: 测试文章
---

# 一级标题

> [!NOTE]
> Note line.

> [!TIP]
> Tip line.

> [!IMPORTANT]
> Important line.

> [!WARNING]
> Warning line.

> [!CAUTION]
> Caution line.

| Left | Center | Right |
| :--- | :----: | ----: |
| a    | b      | c     |

- [x] Done task
- [ ] Open task

Text with **bold**, *italic*, ~~strike~~, `code`, ^2^, ~2~, $a+b$, [link](https://example.com), ![img](pic.png), and ref[^fn1].

$$
E = mc^2
$$

```rust
let x = 1;
```

[^fn1]: Footnote preview text.
";

    let parsed = parse_document(doc);
    assert!(parsed.body_start > 0);

    // Headings & outline
    assert_eq!(parsed.headings.len(), 1);
    assert_eq!(parsed.headings[0].level, 1);
    assert_eq!(parsed.headings[0].title, "一级标题");

    let h_block = parsed
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::Heading {
                level,
                range,
                marker_range,
                text_range,
            } => Some((*level, range, marker_range, text_range)),
            _ => None,
        })
        .expect("heading block");
    assert_eq!(h_block.0, 1);
    assert_eq!(&doc[h_block.2.clone()], "# ");
    assert_eq!(&doc[h_block.3.clone()], "一级标题");
    assert_eq!(&doc[h_block.1.clone()], "# 一级标题\n");

    // All 5 GitHub Alerts
    let alerts: Vec<AlertKind> = parsed
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::BlockQuote {
                alert: Some(kind),
                marker_ranges,
                ..
            } => {
                assert!(marker_ranges.len() >= 2);
                Some(*kind)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        alerts,
        vec![
            AlertKind::Note,
            AlertKind::Tip,
            AlertKind::Important,
            AlertKind::Warning,
            AlertKind::Caution,
        ]
    );

    // Table
    let table = parsed
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::Table {
                range,
                alignments,
                rows,
            } => Some((range, alignments, rows)),
            _ => None,
        })
        .expect("table block");
    assert_eq!(
        table.1,
        &vec![
            TableAlignment::Left,
            TableAlignment::Center,
            TableAlignment::Right
        ]
    );
    assert_eq!(table.2.len(), 2);
    assert!(table.2[0].is_header);
    assert!(!table.2[1].is_header);
    assert_eq!(table.2[1].cells[0].text, "a");
    assert!(doc[table.0.clone()].contains("| Left | Center | Right |"));

    // Task list items
    let tasks: Vec<(&str, bool)> = parsed
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::ListItem {
                task_checkbox: Some((cb_range, checked)),
                ..
            } => Some((&doc[cb_range.clone()], *checked)),
            _ => None,
        })
        .collect();
    assert_eq!(tasks, vec![("[x]", true), ("[ ]", false)]);

    // Code block
    let code = parsed
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::CodeBlock {
                lang,
                code_range,
                fence_ranges,
                ..
            } => Some((lang, code_range, fence_ranges)),
            _ => None,
        })
        .expect("code block");
    assert_eq!(code.0.as_deref(), Some("rust"));
    assert_eq!(&doc[code.1.clone()], "let x = 1;\n");
    assert_eq!(&doc[code.2[0].clone()], "```rust");
    assert_eq!(&doc[code.2[1].clone()], "```");

    // Math block
    let math_block = parsed
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::MathBlock {
                range,
                content_range,
            } => Some((range, content_range)),
            _ => None,
        })
        .expect("math block");
    assert_eq!(&doc[math_block.0.clone()].trim(), &"$$\nE = mc^2\n$$");
    assert_eq!(&doc[math_block.1.clone()].trim(), &"E = mc^2");

    // Footnote def & preview
    assert_eq!(
        parsed.footnotes.get("fn1").map(String::as_str),
        Some("Footnote preview text.")
    );

    // Inline checks
    let mut saw_bold = false;
    let mut saw_italic = false;
    let mut saw_strike = false;
    let mut saw_code = false;
    let mut saw_sup = false;
    let mut saw_sub = false;
    let mut saw_inline_math = false;
    let mut saw_link = false;
    let mut saw_image = false;
    let mut saw_fn_ref = false;

    for inline in &parsed.inlines {
        match inline {
            Inline::Bold {
                full_range,
                content_range,
                marker_ranges,
            } => {
                saw_bold = true;
                assert_eq!(&doc[full_range.clone()], "**bold**");
                assert_eq!(&doc[content_range.clone()], "bold");
                assert_eq!(&doc[marker_ranges[0].clone()], "**");
                assert_eq!(&doc[marker_ranges[1].clone()], "**");
            }
            Inline::Italic {
                full_range,
                content_range,
                ..
            } => {
                saw_italic = true;
                assert_eq!(&doc[full_range.clone()], "*italic*");
                assert_eq!(&doc[content_range.clone()], "italic");
            }
            Inline::Strikethrough {
                full_range,
                content_range,
                ..
            } => {
                saw_strike = true;
                assert_eq!(&doc[full_range.clone()], "~~strike~~");
                assert_eq!(&doc[content_range.clone()], "strike");
            }
            Inline::InlineCode {
                full_range,
                content_range,
                ..
            } => {
                saw_code = true;
                assert_eq!(&doc[full_range.clone()], "`code`");
                assert_eq!(&doc[content_range.clone()], "code");
            }
            Inline::Superscript {
                full_range,
                content_range,
                ..
            } => {
                saw_sup = true;
                assert_eq!(&doc[full_range.clone()], "^2^");
                assert_eq!(&doc[content_range.clone()], "2");
            }
            Inline::Subscript {
                full_range,
                content_range,
                ..
            } => {
                saw_sub = true;
                assert_eq!(&doc[full_range.clone()], "~2~");
                assert_eq!(&doc[content_range.clone()], "2");
            }
            Inline::InlineMath {
                full_range,
                content_range,
                ..
            } => {
                saw_inline_math = true;
                assert_eq!(&doc[full_range.clone()], "$a+b$");
                assert_eq!(&doc[content_range.clone()], "a+b");
            }
            Inline::Link {
                full_range,
                text_range,
                url,
                marker_ranges,
                ..
            } => {
                saw_link = true;
                assert_eq!(&doc[full_range.clone()], "[link](https://example.com)");
                assert_eq!(&doc[text_range.clone()], "link");
                assert_eq!(url, "https://example.com");
                assert_eq!(&doc[marker_ranges[0].clone()], "[");
                assert_eq!(&doc[marker_ranges[1].clone()], "](https://example.com)");
            }
            Inline::Image {
                full_range,
                alt,
                src,
                ..
            } => {
                saw_image = true;
                assert_eq!(&doc[full_range.clone()], "![img](pic.png)");
                assert_eq!(alt, "img");
                assert_eq!(src, "pic.png");
            }
            Inline::FootnoteRef { full_range, label } => {
                saw_fn_ref = true;
                assert_eq!(&doc[full_range.clone()], "[^fn1]");
                assert_eq!(label, "fn1");
            }
        }
    }

    assert!(saw_bold);
    assert!(saw_italic);
    assert!(saw_strike);
    assert!(saw_code);
    assert!(saw_sup);
    assert!(saw_sub);
    assert!(saw_inline_math);
    assert!(saw_link);
    assert!(saw_image);
    assert!(saw_fn_ref);
}

#[test]
fn parser_leaves_definition_lists_and_wikilinks_disabled() {
    let doc = "Term\n: Definition\n\nSee [[WikiPage]].\n";
    let parsed = parse_document(doc);
    assert!(
        parsed
            .inlines
            .iter()
            .all(|i| !matches!(i, Inline::Link { .. }))
    );
    assert!(
        parsed
            .blocks
            .iter()
            .any(|b| matches!(b, Block::Paragraph { .. }))
    );
}

#[test]
fn diff_paragraphs_and_cjk_inline_spans() {
    let old_md = "\
# 标题

今天写第一段文字，using Rust editor.

Keep this paragraph unchanged.

Removed legacy section.
";
    let new_md = "\
# 标题

今天写第二段文字，using GPUI editor.

Keep this paragraph unchanged.

Fresh closing note.
";

    let diffs = diff_paragraphs(old_md, new_md);
    assert_eq!(diffs.len(), 5);
    assert_eq!(diffs[0].kind, DiffChangeKind::Equal);
    assert_eq!(diffs[1].kind, DiffChangeKind::Modified);
    assert_eq!(diffs[2].kind, DiffChangeKind::Equal);
    assert_eq!(diffs[3].kind, DiffChangeKind::Deleted);
    assert_eq!(diffs[4].kind, DiffChangeKind::Added);

    let modified_spans = &diffs[1].inline_spans;
    assert!(
        modified_spans
            .iter()
            .any(|s| s.kind == InlineDiffKind::Deleted && s.text == "一")
    );
    assert!(
        modified_spans
            .iter()
            .any(|s| s.kind == InlineDiffKind::Inserted && s.text == "二")
    );
    assert!(
        modified_spans
            .iter()
            .any(|s| s.kind == InlineDiffKind::Deleted && s.text == "Rust")
    );
    assert!(
        modified_spans
            .iter()
            .any(|s| s.kind == InlineDiffKind::Inserted && s.text == "GPUI")
    );

    // Fenced code block with blank line inside stays one block.
    let code_old = "```rust\nlet a = 1;\n\nlet b = 2;\n```\n";
    let code_new = "```rust\nlet a = 1;\n\nlet b = 3;\n```\n";
    let code_diffs = diff_paragraphs(code_old, code_new);
    assert_eq!(code_diffs.len(), 1);
    assert_eq!(code_diffs[0].kind, DiffChangeKind::Modified);
}

#[test]
fn gutter_diff_and_revert_hunk_round_trip() {
    let base = "line 1\nline 2\nline 3\nline 4\n";
    let current = "line 1\nline TWO\nline 3\nline 4\nline 5\n";

    let hunks = compute_gutter_diff(base, current);
    assert_eq!(hunks.len(), 2);

    assert_eq!(hunks[0].kind, GutterHunkKind::Modified);
    assert_eq!(hunks[0].old_lines, 2..3);
    assert_eq!(hunks[0].new_lines, 2..3);

    assert_eq!(hunks[1].kind, GutterHunkKind::Added);
    assert_eq!(hunks[1].old_lines, 5..5);
    assert_eq!(hunks[1].new_lines, 5..6);

    // Reverting only hunk 0 keeps hunk 1 intact.
    let reverted_first = revert_hunk(current, &hunks[0]);
    assert_eq!(reverted_first, "line 1\nline 2\nline 3\nline 4\nline 5\n");

    // Recompute and revert remaining hunk -> matches base byte-for-byte.
    let remaining = compute_gutter_diff(base, &reverted_first);
    assert_eq!(remaining.len(), 1);
    let fully_reverted = revert_hunk(&reverted_first, &remaining[0]);
    assert_eq!(fully_reverted, base);

    // Deletion hunk revert test (including CRLF without trailing newline).
    let base_del = "a\r\nb\r\nc";
    let cur_del = "a\r\nc";
    let del_hunks = compute_gutter_diff(base_del, cur_del);
    assert_eq!(del_hunks.len(), 1);
    assert_eq!(del_hunks[0].kind, GutterHunkKind::Deleted);
    assert_eq!(revert_hunk(cur_del, &del_hunks[0]), base_del);
}

#[test]
fn export_html_and_rich_html() {
    let doc = "\
---
title: Warm Essay
date: 2026-12-04
---

# Warm Essay

> [!NOTE]
> Remember the warm palette.

| Key | Val |
| --- | --- |
| A   | B   |

```rust
let n = 42;
```

Visit [NAoi](https://example.com)[^1].

[^1]: Footnote note.
";

    let day_html = export_html(doc, "day");
    assert!(day_html.starts_with("<!DOCTYPE html>"));
    assert!(day_html.contains("<title>Warm Essay</title>"));
    assert!(!day_html.contains("date: 2026-12-04"));
    assert!(day_html.contains("#FAF6EF"));
    assert!(day_html.contains("#C8743C"));
    assert!(day_html.contains("#5E8C8A"));
    assert!(day_html.contains("markdown-alert-note"));
    assert!(day_html.contains("<table>"));
    assert!(day_html.contains("language-rust"));

    let night_html = export_html(doc, "Night");
    assert!(night_html.contains("#2A2420"));
    assert!(night_html.contains("#E0A06A"));

    let rich = export_rich_html(doc);
    assert!(!rich.contains("<!DOCTYPE"));
    assert!(!rich.contains("<style>"));
    assert!(!rich.contains("date: 2026-12-04"));
    assert!(rich.starts_with("<section style=\""));
    assert!(rich.contains("border-left: 3px solid #5E8C8A"));
    assert!(rich.contains("color: #C8743C"));
}

#[test]
fn empty_frontmatter_and_single_line_json_edits() {
    let empty_yaml = "---\n---\nBody\n";
    let updated_yaml = update_front_matter(
        empty_yaml,
        &FrontMatterEdits {
            title: Some("First".to_string()),
            draft: Some(true),
            ..Default::default()
        },
    )
    .expect("empty YAML append");
    assert_eq!(updated_yaml, "---\ntitle: First\ndraft: true\n---\nBody\n");

    let empty_toml = "+++\n+++\nBody\n";
    let updated_toml = update_front_matter(
        empty_toml,
        &FrontMatterEdits {
            title: Some("First".to_string()),
            ..Default::default()
        },
    )
    .expect("empty TOML append");
    assert_eq!(updated_toml, "+++\ntitle = \"First\"\n+++\nBody\n");

    let inline_json = "{\"title\": \"Old\"}\nBody\n";
    let updated_json = update_front_matter(
        inline_json,
        &FrontMatterEdits {
            title: Some("New".to_string()),
            draft: Some(false),
            ..Default::default()
        },
    )
    .expect("inline JSON edit");
    assert_eq!(
        updated_json,
        "{\"title\": \"New\", \"draft\": false}\nBody\n"
    );

    let recent_json = "{\n  \"title\": \"Prev\",\n  \"date\": \"2026-11-01 10:00:00\",\n  \"tags\": [\"x\"],\n  \"layout\": \"post\"\n}\n\nText\n";
    let scaffolded = scaffold_new_article(&[recent_json], "JSON Next", "2026-12-04T09:15:30");
    assert_eq!(scaffolded.format, FrontMatterFormat::Json);
    let meta = extract_meta_from_doc(&scaffolded.content);
    assert_eq!(meta.title.as_deref(), Some("JSON Next"));
    assert_eq!(meta.date.as_deref(), Some("2026-12-04 09:15:30"));
    assert!(meta.tags.is_empty());
    assert_eq!(
        meta.extra_fields,
        vec![("layout".to_string(), "post".to_string())]
    );
}

#[test]
fn parser_handles_setext_autolink_reflink_double_backtick_and_multiparagraph_footnote() {
    let doc = "\
Setext Title
============

See <https://naoi.dev>, [ref link][r1], and ``code with `backtick` ``[^mp].

[r1]: https://example.org

[^mp]: First paragraph.

    Second paragraph.
";
    let parsed = parse_document(doc);
    assert_eq!(parsed.headings.len(), 1);
    assert_eq!(parsed.headings[0].title, "Setext Title");

    let mut saw_autolink = false;
    let mut saw_reflink = false;
    let mut saw_double_code = false;
    for inline in &parsed.inlines {
        match inline {
            Inline::Link {
                full_range,
                text_range,
                url,
                ..
            } => {
                if url == "https://naoi.dev" {
                    saw_autolink = true;
                    assert_eq!(&doc[full_range.clone()], "<https://naoi.dev>");
                    assert_eq!(&doc[text_range.clone()], "https://naoi.dev");
                } else if url == "https://example.org" {
                    saw_reflink = true;
                    assert_eq!(&doc[full_range.clone()], "[ref link][r1]");
                    assert_eq!(&doc[text_range.clone()], "ref link");
                }
            }
            Inline::InlineCode {
                full_range,
                content_range,
                ..
            } => {
                saw_double_code = true;
                assert_eq!(&doc[full_range.clone()], "``code with `backtick` ``");
                assert_eq!(&doc[content_range.clone()], "code with `backtick` ");
            }
            _ => {}
        }
    }
    assert!(saw_autolink);
    assert!(saw_reflink);
    assert!(saw_double_code);
    assert_eq!(
        parsed.footnotes.get("mp").map(String::as_str),
        Some("First paragraph. Second paragraph.")
    );
}

#[test]
fn gutter_revert_start_and_empty_edge_cases() {
    let base = "first\nsecond\n";
    let cur = "second\n";
    let hunks = compute_gutter_diff(base, cur);
    assert_eq!(hunks.len(), 1);
    assert_eq!(hunks[0].anchor_line(), 1);
    assert_eq!(revert_hunk(cur, &hunks[0]), base);

    let added_from_empty = compute_gutter_diff("", "hello\n");
    assert_eq!(added_from_empty.len(), 1);
    assert_eq!(revert_hunk("hello\n", &added_from_empty[0]), "");
}


#[test]
fn new_article_scaffold_handles_cjk_file_names() {
    // "自我介绍" is 12 bytes; byte 10 falls inside the fourth character.
    let docs = [
        ("---\ntitle: 自我介绍\n---\n正文\n", Some("自我介绍.md")),
        ("# 标题\n", Some("中文文件名很长的文章.md")),
        ("---\ntitle: x\n---\n", Some("2024-05-17-自我介绍.md")),
    ];
    let draft =
        naoi_md::scaffold_new_article_with_filenames(&docs, "新文章", "2026-12-05T05:55:53");
    assert!(draft.filename.ends_with("新文章.md"), "{}", draft.filename);
}

#[test]
fn meta_from_cjk_file_name_without_date() {
    let meta = naoi_md::extract_meta(
        "没有日期的正文\n",
        &naoi_md::ExtractContext {
            file_name: Some("自我介绍.md"),
            modified_time: None,
        },
    );
    assert_eq!(meta.date, None);
}
