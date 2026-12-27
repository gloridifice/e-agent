#[cfg(unix)]
use super::Document;
use super::resolve_files;
use std::fs;

#[test]
fn only_standalone_delivery_links_resolve_and_keep_the_real_file_identity() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path();
    fs::create_dir(cwd.join("reports")).unwrap();
    fs::write(cwd.join("reports/my report.md"), "hello").unwrap();
    let body = r#"[ordinary](reports/my%20report.md)

[untrusted.exe](<reports/my report.md> "attachment")

`[code](reports/my%20report.md "attachment")`

> [quote](reports/my%20report.md "attachment")

See [inline](reports/my%20report.md "attachment").

![photo](reports/my%20report.md "attachment")

[again](reports/my%20report.md "attachment")

```
[code](reports/my%20report.md "attachment")
```"#;
    let files = resolve_files(body, cwd).files;
    assert_eq!(files.len(), 2);
    for marker in [
        r#"[untrusted.exe](<reports/my report.md> "attachment")"#,
        r#"[again](reports/my%20report.md "attachment")"#,
    ] {
        let doc = &files[marker];
        assert_eq!(doc.file.path.file_name().unwrap(), "my report.md");
        assert_eq!(doc.file.bytes, 5);
        assert_eq!(doc.read().unwrap().full_text().as_deref(), Some("hello"));
    }
    fs::write(cwd.join("reports/my report.md"), "replaced").unwrap();
    assert!(files.values().all(|doc| doc.read().is_none()));
}

#[test]
fn consecutive_deliveries_share_a_block_without_crossing_other_markdown() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("report.md"), "hello").unwrap();
    let a = r#"[甲](report.md "attachment")"#;
    let b = r#"[B](report.md "attachment")"#;
    for separator in [
        "Notes",
        "[link](report.md)",
        "![image](preview.png)",
        r#"[lost](missing.md "attachment")"#,
    ] {
        let body = format!("{a}\r\n\r\n{b}\n\n{separator}\n\n{b}\n{a}");
        let delivery = resolve_files(&body, temp.path());
        let display = delivery.display.unwrap();
        let doc = markdown::to_mdast(&display, &markdown::ParseOptions::gfm()).unwrap();
        let blocks = doc.children().unwrap();
        assert_eq!(blocks.len(), 3, "{display}");
        for (block, expected) in [(&blocks[0], [a, b]), (&blocks[2], [b, a])] {
            let links = super::markers(block)
                .unwrap()
                .map(|link| {
                    let span = link.position.as_ref().unwrap();
                    &display[span.start.offset..span.end.offset]
                })
                .collect::<Vec<_>>();
            assert_eq!(links, expected);
            assert!(links.iter().all(|link| delivery.files.contains_key(*link)));
        }
    }
}

#[test]
fn delivery_size_and_type_limit_preview_but_not_the_card_or_reveal() {
    let temp = tempfile::tempdir().unwrap();
    let binary = r#"[setup](setup.exe "attachment")"#;
    fs::write(temp.path().join("setup.exe"), b"not an executable").unwrap();
    let delivery = resolve_files(binary, temp.path());
    let setup = &delivery.files[binary];
    assert!(setup.recheck().is_some());
    assert!(setup.read().is_none());

    let path = temp.path().join("report.txt");
    let file = fs::File::create(&path).unwrap();
    let marker = r#"[report](report.txt "attachment")"#;
    let limit = 16 * 1024 * 1024;
    for bytes in [limit + 1, limit] {
        file.set_len(bytes).unwrap();
        let delivery = resolve_files(marker, temp.path());
        let doc = delivery.files.get(marker).expect("missing file card");
        assert_eq!(doc.file.bytes, bytes);
        assert_eq!(
            doc.recheck().unwrap().canonicalize().unwrap(),
            path.canonicalize().unwrap()
        );
        assert_eq!(doc.read().is_some(), bytes <= limit);
    }
}

#[test]
fn delivery_markers_do_not_expand_project_or_image_authority() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    fs::create_dir(&cwd).unwrap();
    let external = temp.path().join("outside.png");
    fs::write(&external, "outside").unwrap();
    fs::write(cwd.join("ok.png"), "image").unwrap();
    let mut body = String::new();
    for target in [
        "../outside.png",
        "%2e%2e%2foutside.png",
        "../project/ok.png",
        "ok.png:stream",
        "missing",
        ".",
        "https://example.org/test.png",
        "file://server/share/test.png",
        "//server/share/test.png",
        "%5c%5cserver%5ctest.png",
        &external.to_string_lossy().replace('\\', "/"),
        url::Url::from_file_path(&external).unwrap().as_str(),
    ] {
        body.push_str(&format!("[file](<{target}> \"attachment\")\n\n"));
    }
    assert!(resolve_files(&body, &cwd).files.is_empty());
    body.push_str("[image](ok.png \"attachment\")");
    let files = resolve_files(&body, &cwd).files;
    assert_eq!(files.len(), 1);
    assert!(files.values().next().unwrap().file.image);
    assert!(
        super::super::images::prepare(
            &body,
            &cwd,
            1,
            |_| panic!("automatic file preview"),
            |_| panic!("unexpected fetch")
        )
        .is_none()
    );
}

#[cfg(unix)]
#[test]
fn delayed_preview_rejects_a_replaced_directory() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    fs::create_dir_all(cwd.join("docs")).unwrap();
    fs::write(cwd.join("docs/a.txt"), "inside").unwrap();
    let doc = Document::resolve(&cwd, "docs/a.txt").unwrap();
    fs::rename(cwd.join("docs"), temp.path().join("outside")).unwrap();
    std::os::unix::fs::symlink(temp.path().join("outside"), cwd.join("docs")).unwrap();
    assert!(doc.recheck().is_none());
    assert!(doc.read().is_none());
}
