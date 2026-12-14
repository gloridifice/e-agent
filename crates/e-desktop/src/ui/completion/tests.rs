use super::{Query, Suggestion, paths};
use std::fs;

fn suggestion(value: &str, description: &str) -> Suggestion {
    Suggestion {
        value: value.into(),
        description: description.into(),
        skill: value.starts_with("/skill:"),
    }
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
    for name in ["src/深层", "src/readme", ".git", "build"] {
        fs::create_dir_all(root.join(name)).unwrap();
    }
    for name in [
        "src/深层/readme.md",
        "src/README.txt",
        ".git/README",
        "build/readme",
    ] {
        fs::write(root.join(name), "").unwrap();
    }
    fs::write(root.join(".gitignore"), "build/\n").unwrap();
    let mut index = paths::Index::default();
    let mut search = |needle: &str| {
        index
            .search(&paths::Request {
                id: 1,
                cwd: root.into(),
                needle: needle.into(),
            })
            .into_iter()
            .map(|s| s.value)
            .collect::<Vec<_>>()
    };
    assert_eq!(search("rdm"), ["src/README.txt", "src/深层/readme.md"]);
    assert_eq!(search("src/ea"), ["src/readme/", "src/README.txt"]);
    assert!(search("src/rdm").is_empty());
    assert_eq!(search("src/深层"), ["src/深层/readme.md"]);
    assert!(search(".git/").is_empty());
    assert!(search("../").is_empty());
}
