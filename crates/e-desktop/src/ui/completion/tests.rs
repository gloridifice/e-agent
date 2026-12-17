use super::{Kind, Query, Source, Suggestion, paths, suggestion::highlights};
use std::fs;

fn suggestion(value: &str, description: &str) -> Suggestion {
    let source = if value.starts_with("/skill:") {
        Source::Skill
    } else if value.starts_with('/') {
        Source::Local
    } else if value.ends_with('/') {
        Source::Folder
    } else {
        Source::File
    };
    Suggestion::new(source, value, description)
}

#[test]
fn slash_and_skill_fill_only_the_prefix_and_keep_the_prompt() {
    let rows = vec![
        suggestion("/new", "新建"),
        suggestion("/skill:code-review", "审查变更"),
    ];
    for (prefix, expected) in [
        ("/nw", 0),
        ("/crv", 1),
        ("/skill", 1),
        ("/skill:cr", 1),
        ("/skill 审查", 1),
    ] {
        let mut text = format!("{prefix}请处理\n第二行");
        let q = Query::parse(&text, prefix.len()).unwrap();
        let options = q.commands(rows.clone());
        assert_eq!(options, [rows[expected].clone()]);
        let edit = q.replacement(&options[0], &text);
        text.replace_range(q.range, &edit.value);
        assert_eq!(text, format!("{} 请处理\n第二行", rows[expected].value));
        assert_eq!(&text[edit.cursor..], "请处理\n第二行");
        assert_eq!(
            edit.label.as_deref(),
            (expected == 1).then_some("code-review")
        );
    }
    let prompt = "/skill:code-review 消息";
    assert!(Query::parse(prompt, prompt.len()).is_none());
}

#[test]
fn quoted_directory_keeps_the_caret_inside_until_the_file_is_accepted() {
    let mut text = "看看 @文 后文".to_owned();
    let q = Query::parse(&text, "看看 @文".len()).unwrap();
    let dir = q.replacement(&suggestion("中文 目录/", ""), &text);
    assert!(dir.label.is_none());
    text.replace_range(q.range, &dir.value);
    assert_eq!(&text[..dir.cursor], "看看 @\"中文 目录/");
    text.insert_str(dir.cursor, "文件");
    let q = Query::parse(&text, dir.cursor + "文件".len()).unwrap();
    assert_eq!(q.needle, "中文 目录/文件");
    let file = q.replacement(&suggestion("中文 目录/文件.rs", ""), &text);
    assert_eq!(file.label.as_deref(), Some("@文件.rs"));
    text.replace_range(q.range, &file.value);
    assert_eq!(text, "看看 @\"中文 目录/文件.rs\" 后文");
    assert_eq!(&text[file.cursor..], "后文");
    assert!(Query::parse(&text, file.cursor).is_none());
    assert!(Query::parse("name@host", 9).is_none());
    let mut inline = "@文请看".to_owned();
    let q = Query::parse(&inline, "@文".len()).unwrap();
    let edit = q.replacement(&suggestion("文档.rs", ""), &inline);
    inline.replace_range(q.range, &edit.value);
    assert_eq!(inline, "@文档.rs 请看");
}

#[test]
fn global_fuzzy_search_respects_ignores_and_a_separator_limits_search_to_one_level() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for name in ["src/深层", "src/readme", "src/xfoo", ".git", "build"] {
        fs::create_dir_all(root.join(name)).unwrap();
    }
    for name in [
        "src/深层/readme.md",
        "src/README.txt",
        "src/readme.tmp",
        "src/readme.keep.tmp",
        "src/foo.txt",
        ".git/README",
        "build/readme",
    ] {
        fs::write(root.join(name), "").unwrap();
    }
    fs::write(root.join(".gitignore"), "build/\n*.tmp\n").unwrap();
    fs::write(root.join("src/.gitignore"), "!*.keep.tmp\n").unwrap();
    let mut index = paths::Index::default();
    let mut search = |needle: &str| {
        index
            .search(
                &paths::Request {
                    id: 1,
                    cwd: root.into(),
                    needle: needle.into(),
                },
                |_| false,
            )
            .unwrap()
            .unwrap()
            .rows
            .into_iter()
            .map(|s| s.value)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        search("rdm"),
        [
            "src/README.txt",
            "src/readme.keep.tmp",
            "src/深层/readme.md"
        ]
    );
    assert!(!search("").iter().any(|s| s == "build/"));
    assert_eq!(search("build/"), ["build/readme"]);
    assert_eq!(
        search("src/ea"),
        ["src/readme/", "src/README.txt", "src/readme.keep.tmp"]
    );
    assert_eq!(search("src/foo"), ["src/xfoo/", "src/foo.txt"]);
    assert!(search("src/rdm").is_empty());
    assert_eq!(search("src/深层"), ["src/深层/readme.md"]);
    for needle in [".git/", "../", "/absolute", "src/../../"] {
        let req = paths::Request {
            id: 2,
            cwd: root.into(),
            needle: needle.into(),
        };
        assert_eq!(
            index.search(&req, |_| false).unwrap_err(),
            paths::Failure::Forbidden
        );
    }
}

fn parse(text: &str) -> Query {
    Query::parse(text, text.len()).unwrap()
}

#[test]
fn command_search_finds_aliases_and_descriptions_without_a_skill_prefix_flood() {
    let rows = vec![
        suggestion("/settings", "打开设置"),
        suggestion("/quit", "关闭标签"),
        Suggestion::new(Source::Extension, "/organize", "Manage a project"),
        suggestion("/skill:review", "Use this skill for 审查"),
        suggestion("/skill:search", "Inspect files"),
        suggestion("/skill:ex", "Exact"),
    ];
    let lookup = |query: &str| {
        parse(query)
            .commands(rows.clone())
            .into_iter()
            .map(|s| s.value)
            .collect::<Vec<_>>()
    };
    assert_eq!(lookup("/q"), ["/quit"]);
    assert_eq!(lookup("/EXIT"), ["/quit"]);
    assert_eq!(lookup("/ex"), ["/skill:ex", "/quit"]);
    assert_eq!(lookup("/打开"), ["/settings"]);
    assert_eq!(lookup("/project"), ["/organize"]);
    assert_eq!(lookup("/s"), ["/settings", "/skill:search"]);
    assert_eq!(lookup("/sk"), ["/skill:"]);
    assert_eq!(lookup("/skill:sk"), ["/skill:review"]);
    assert!(parse("/sk").commands(vec![rows[0].clone()]).is_empty());
    assert!(Query::parse("/skill \n", 8).is_none());
    assert_eq!(lookup("/skill  审查"), ["/skill:review"]);
    assert_eq!(
        lookup("/skill:"),
        ["/skill:review", "/skill:search", "/skill:ex"]
    );
    let mut text = "  /se 后续内容".to_owned();
    let q = Query::parse(&text, "  /se".len()).unwrap();
    let edit = q.replacement(&rows[0], &text);
    text.replace_range(q.range, &edit.value);
    assert_eq!(text, "  /settings 后续内容");
    assert_eq!(&text[edit.cursor..], "后续内容");
}

#[test]
fn folded_highlights_cover_original_graphemes_and_prefer_contiguous_matches() {
    assert_eq!(highlights("/README", "rdm"), [1..2, 4..6]);
    assert_eq!(highlights("Aardvark", "ar"), vec![1..3]);
    assert_eq!(highlights("审查代码", "审代"), [0..3, 6..9]);
    assert_eq!(highlights("İstanbul", "i"), vec![0..2]);
    assert_eq!(highlights("a\u{301}bc", "ab"), vec![0..4]);
    assert!(highlights("file", "other").is_empty());
}

#[test]
fn compact_arguments_offer_only_known_pi_models_and_leave_instructions_alone() {
    use e_runtime::{BackendId, agent::ModelSelection, shared_session::Route};
    for text in [
        "/compact ",
        "/compact summarize this",
        "/compact unset-model ",
        "/compact set-model p/m ",
    ] {
        assert!(Query::parse(text, text.len()).is_none());
    }
    let mut text = " /compact se".to_owned();
    let q = parse(&text);
    assert_eq!(q.kind, Kind::Compact);
    let edit = q.replacement(&q.arguments(&[])[0], &text);
    text.replace_range(q.range, &edit.value);
    assert_eq!(text, " /compact set-model ");
    let q = parse(&text);
    assert_eq!(q.kind, Kind::Model);
    let route = |backend| Route {
        backend,
        model: Some(ModelSelection {
            provider: "local".into(),
            model: "x".into(),
            reasoning_effort: None,
        }),
    };
    let pi = route(BackendId::Pi);
    let other = route(BackendId::Codex);
    assert!(q.arguments(std::slice::from_ref(&other)).is_empty());
    let models = q.arguments(&[pi.clone(), pi, other]);
    assert_eq!(models.len(), 1);
    let edit = q.replacement(&models[0], &text);
    text.replace_range(q.range, &edit.value);
    assert_eq!(text, " /compact set-model local/x ");
    assert_eq!(parse("/compact u").arguments(&[])[0].value, "unset-model");
}

#[test]
fn mention_boundary_accepts_chinese_prose_and_preserves_email_and_inline_suffix() {
    for prefix in ["看看", "参考：", "文档（", "，", "📂 ", "比较\n"] {
        let mut text = format!("{prefix}@ma再看");
        let q = Query::parse(&text, prefix.len() + 3).unwrap();
        assert_eq!(q.needle, "ma");
        let edit = q.replacement(&suggestion("src/main.rs", ""), &text);
        text.replace_range(q.range, &edit.value);
        assert_eq!(text, format!("{prefix}@src/main.rs 再看"));
        assert_eq!(&text[edit.cursor..], "再看");
        assert_eq!(edit.label.as_deref(), Some("@main.rs"));
    }
    for text in [
        "name@example.org",
        "user+alias@host",
        "foo@bar",
        "abc @src/ text",
        "@\"two\nlines",
    ] {
        assert!(Query::parse(text, text.len()).is_none(), "{text}");
    }
    assert_eq!(parse(r"参考：@src\mod").needle, "src/mod");
    let quoted = parse("参考：@\"中文 @工具/ma");
    assert_eq!(quoted.needle, "中文 @工具/ma");
    assert_eq!(quoted.range.start, "参考：".len());
    assert_eq!(parse("@\"中文 @工具/a\" 另看@ma").needle, "ma");
}

#[test]
fn ignored_siblings_are_cancellable_during_project_search() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".gitignore"), "*.tmp\n").unwrap();
    for n in 0..32 {
        fs::write(dir.path().join(format!("ignored-{n}.tmp")), "").unwrap();
    }
    let request = paths::Request {
        id: 1,
        cwd: dir.path().to_owned(),
        needle: "ignored".into(),
    };
    let calls = std::cell::Cell::new(0);
    let cancelled = paths::Index::default()
        .search(&request, |work| {
            if matches!(work, paths::Work::Scan) {
                calls.set(calls.get() + 1);
            }
            calls.get() > 6
        })
        .unwrap();
    assert!(cancelled.is_none());
}

#[test]
fn root_browsing_and_incremental_search_keep_matches_beyond_the_first_page() {
    use std::cell::Cell;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("file.rs"), "").unwrap();
    for n in 0..140 {
        fs::write(root.join(format!("src/file{n:03}.rs")), "").unwrap();
    }
    let mut index = paths::Index::default();
    let request = |needle: &str| paths::Request {
        id: 1,
        cwd: root.into(),
        needle: needle.into(),
    };
    let direct = index.search(&request(""), |_| false).unwrap().unwrap();
    assert_eq!(direct.rows[0].source, Source::Folder);
    assert_eq!(direct.rows[0].value, "src/");
    assert_eq!(direct.rows[1].value, "file.rs");
    assert_eq!(direct.total, 2);
    let calls = Cell::new(0);
    assert!(
        index
            .search(&request("file"), |_| {
                calls.set(calls.get() + 1);
                calls.get() >= 5
            })
            .unwrap()
            .is_none()
    );
    let files = index.search(&request("file"), |_| false).unwrap().unwrap();
    assert_eq!(files.total, 141);
    assert_eq!(files.rows.len(), 100);
    assert!(!files.rows.iter().any(|s| s.value == "src/file139.rs"));
    assert_eq!(
        index
            .search(&request("src/"), |_| false)
            .unwrap()
            .unwrap()
            .total,
        140
    );
    calls.set(0);
    let narrowed = index
        .search(&request("file139"), |_| {
            calls.set(calls.get() + 1);
            false
        })
        .unwrap()
        .unwrap();
    assert!(
        calls.get() < 10,
        "a folder lookup must not evict the project scan"
    );
    assert_eq!(narrowed.rows[0].value, "src/file139.rs");
    assert_eq!(narrowed.total, 1);
    assert_eq!(
        index
            .search(&request("src"), |_| false)
            .unwrap()
            .unwrap()
            .rows[0]
            .value,
        "src/"
    );
    assert_eq!(
        index.search(&request("missing/"), |_| false).unwrap_err(),
        paths::Failure::Missing
    );
    assert_eq!(
        index.search(&request("file.rs/"), |_| false).unwrap_err(),
        paths::Failure::Missing
    );
}

#[test]
fn caret_popup_flips_and_fits_a_narrow_viewport() {
    use super::overlay::placement;
    use gpui::{point, px, size};
    let view = size(px(320.), px(400.));
    let near = |y| {
        placement(
            view,
            point(px(300.), px(y)),
            px(20.),
            gpui::Bounds::new(point(px(0.), px(y)), size(px(300.), px(20.))),
            px(16.),
            px(44.),
            8,
        )
    };
    let bottom = near(350.);
    assert!(bottom.bottom() < px(350.) && bottom.top() >= px(0.));
    let top = near(20.);
    assert!(top.top() >= px(40.) && top.bottom() <= view.height);
    assert!(top.right() <= view.width && top.left() >= px(0.));
    assert_eq!(bottom.size.width, top.size.width);
    // Space for six whole rows above the editor, or seven below.
    assert_eq!(top.size.height - bottom.size.height, px(44.));
}

#[test]
fn typing_during_a_walk_reuses_the_scan_but_discards_the_old_filter() {
    use super::Generation;
    use paths::Work;
    use std::cell::Cell;

    let project = tempfile::tempdir().unwrap();
    fs::write(project.path().join("README.md"), "").unwrap();
    let mut index = paths::Index::default();
    let generation = Generation::default();
    let mut request = paths::Request {
        id: generation.next(false),
        cwd: project.path().to_owned(),
        needle: "r".into(),
    };
    let next = Cell::new(None);
    let result = index
        .search(&request, |work| {
            if matches!(work, Work::Scan) && next.get().is_none() {
                next.set(Some(generation.next(true)));
            }
            generation.obsolete(request.id, work)
        })
        .unwrap();
    assert!(result.is_none());
    request.id = next.get().unwrap();
    request.needle = "read".into();
    let hits = index
        .search(&request, |work| {
            assert!(matches!(work, Work::Filter));
            generation.obsolete(request.id, work)
        })
        .unwrap()
        .unwrap();
    assert_eq!(hits.rows[0].value, "README.md");
    generation.next(false);
    assert!(generation.obsolete(request.id, Work::Scan));
}
