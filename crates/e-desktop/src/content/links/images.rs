use super::SharedString;
use super::target::{Target, local_path, resolve_local};
use markdown::mdast::Node;
use std::{collections::HashMap, fmt::Write, ops::Range, path::Path};

const MAX_FILES: usize = 64;

pub(crate) fn candidate(body: &str) -> bool {
    if body.contains("![") {
        return true;
    }
    if !(body.contains("](") || body.contains("]:")) {
        return false;
    }
    body.contains(['%', '&'])
        || body.split('.').skip(1).any(|s| {
            let ext = s
                .split(|c: char| !c.is_ascii_alphanumeric())
                .next()
                .unwrap_or_default();
            (3..=4).contains(&ext.len())
                && image::ImageFormat::from_extension(ext)
                    .is_some_and(crate::attachments::image_format)
        })
}

pub(crate) struct Display {
    pub text: SharedString,
    pub groups: Vec<Vec<usize>>,
    pub tables: HashMap<String, (SharedString, usize)>,
}

struct TableEdits {
    range: Range<usize>,
    columns: usize,
    edits: Vec<Edit>,
}

struct Edit {
    range: Range<usize>,
    label: String,
    photos: Vec<usize>,
    hard_break: bool,
}

fn label(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace(['\r', '\n'], " ")
}

// Only the display copy contains gallery markers. The reply and link destinations
// retain their original Markdown, including reference definitions.
pub(crate) fn prepare(
    body: &str,
    cwd: &Path,
    owner: u64,
    mut load: impl FnMut(&Path) -> Option<usize>,
    web: impl FnMut(&url::Url) -> Option<usize>,
) -> Option<Display> {
    render(
        body,
        owner,
        local_path,
        |path| {
            let Target::File(file) = resolve_local(path, cwd)? else {
                return None;
            };
            load(&file)
        },
        Some(web),
    )
}

pub(crate) fn prepare_with(
    body: &str,
    owner: u64,
    destination: fn(&str) -> Option<std::path::PathBuf>,
    load: impl FnMut(&Path) -> Option<usize>,
) -> Option<Display> {
    render(
        body,
        owner,
        destination,
        load,
        None::<fn(&url::Url) -> Option<usize>>,
    )
}

fn render(
    body: &str,
    owner: u64,
    destination: fn(&str) -> Option<std::path::PathBuf>,
    mut load: impl FnMut(&Path) -> Option<usize>,
    mut web: Option<impl FnMut(&url::Url) -> Option<usize>>,
) -> Option<Display> {
    let mut options = markdown::ParseOptions::gfm();
    options.constructs.math_flow = true;
    options.constructs.math_text = true;
    options.constructs.html_flow = false;
    options.constructs.html_text = false;
    let doc = markdown::to_mdast(body, &options).ok()?;
    let mut definitions = HashMap::new();
    let mut nodes = Vec::new();
    let mut tables = Vec::new();
    let mut pending = vec![(&doc, 0, None, false)];
    while let Some((node, mut end, mut table, mut nested)) = pending.pop() {
        match node {
            Node::Definition(def) => {
                definitions.entry(&def.identifier).or_insert(&def.url);
            }
            Node::Blockquote(_) | Node::ListItem(_) => nested = true,
            Node::Table(t) => {
                let pos = node.position()?;
                end = pos.end.offset;
                table = Some(tables.len());
                tables.push(TableEdits {
                    range: pos.start.offset..end,
                    columns: t.align.len(),
                    edits: vec![],
                });
            }
            Node::Paragraph(_) | Node::Heading(_) => {
                end = node.position()?.end.offset;
            }
            Node::Image(_) | Node::ImageReference(_) | Node::Link(_) | Node::LinkReference(_) => {
                nodes.push((node, end, table, nested));
            }
            _ => {}
        }
        if let Some(children) = node.children() {
            pending.extend(
                children
                    .iter()
                    .rev()
                    .map(|child| (child, end, table, nested)),
            );
        }
    }

    let mut files = HashMap::new();
    let mut urls = HashMap::new();
    let mut edits = Vec::new();
    for (node, end, table, nested) in nodes {
        let (url, alt) = match node {
            Node::Image(i) => (&i.url, Some(&i.alt)),
            Node::Link(l) if l.title.as_deref() == Some("attachment") => continue,
            Node::Link(l) => (&l.url, None),
            Node::ImageReference(i) => (*definitions.get(&i.identifier)?, Some(&i.alt)),
            Node::LinkReference(l) => (*definitions.get(&l.identifier)?, None),
            _ => unreachable!(),
        };
        let pos = node.position()?;
        let range = pos.start.offset..pos.end.offset;
        let raw = body.get(range.clone())?;
        if url.len() > 4096 || url.chars().any(char::is_control) || !raw.starts_with(['[', '!']) {
            continue;
        }
        let (name, photo) = if alt.is_some()
            && let Some(fetch) = &mut web
            && let Some(Target::Web(mut url)) = super::target::resolve(url, None)
        {
            url.set_fragment(None);
            let name = url.host_str()?.to_owned();
            let photo = if urls.len() < 16 {
                *urls.entry(url).or_insert_with_key(fetch)
            } else {
                urls.get(&url).copied().flatten()
            };
            (name, photo)
        } else {
            let Some(path) = destination(url) else {
                continue;
            };
            if alt.is_none()
                && !image::ImageFormat::from_path(&path).is_ok_and(crate::attachments::image_format)
            {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let photo = if files.len() < MAX_FILES {
                *files.entry(path.clone()).or_insert_with(|| load(&path))
            } else {
                files.get(&path).copied().flatten()
            };
            (name.to_owned(), photo)
        };
        let caption = label(alt.filter(|s| !s.trim().is_empty()).unwrap_or(&name));
        let target = match table {
            Some(i) if alt.is_some() => &mut tables[i].edits,
            _ => &mut edits,
        };
        if let Some(id) = photo {
            target.push(Edit {
                range: if alt.is_some() { range } else { end..end },
                label: caption.replace('|', "&#124;"),
                photos: vec![id],
                hard_break: nested && table.is_none(),
            });
        } else if alt.is_some() {
            let link = raw.strip_prefix("![]").map_or_else(
                || raw[1..].to_owned(),
                |target| format!("[{caption}]{target}"),
            );
            target.push(Edit {
                range,
                label: link,
                photos: vec![],
                hard_break: false,
            });
        }
    }
    if edits.is_empty() && tables.iter().all(|t| t.edits.is_empty()) {
        return None;
    }
    let mut groups = Vec::new();
    let text = apply(body, 0..body.len(), edits, owner, &mut groups)?;
    // Tables have independent Markdown views. Keep their source intact for Copy.
    let mut cells = HashMap::new();
    for table in tables.into_iter().filter(|t| !t.edits.is_empty()) {
        let raw = body.get(table.range.clone())?;
        let display = apply(body, table.range, table.edits, owner, &mut groups)?;
        cells.insert(raw.to_owned(), (display.into(), table.columns));
    }
    Some(Display {
        text: text.into(),
        groups,
        tables: cells,
    })
}

fn apply(
    body: &str,
    range: Range<usize>,
    mut edits: Vec<Edit>,
    owner: u64,
    groups: &mut Vec<Vec<usize>>,
) -> Option<String> {
    edits.sort_by_key(|edit| edit.range.start);
    let mut text = String::with_capacity(range.len());
    let mut last = range.start;
    let mut edits = edits.into_iter().peekable();
    while let Some(mut edit) = edits.next() {
        text.push_str(body.get(last..edit.range.start)?);
        last = edit.range.end;
        if edit.photos.is_empty() {
            text.push_str(&edit.label);
            continue;
        }
        let linked = edit.range.is_empty();
        while let Some(next) = edits.peek()
            && !next.photos.is_empty()
            && linked == next.range.is_empty()
            && (last == next.range.start
                || !linked && body.get(last..next.range.start)?.trim().is_empty())
        {
            let next = edits.next()?;
            last = next.range.end;
            if !edit.photos.contains(&next.photos[0]) {
                edit.photos.extend(next.photos);
            }
        }
        if linked {
            text.push_str(if edit.hard_break { "  \n" } else { "\n\n" });
        }
        write!(
            text,
            "![{}](e:gallery/{owner}/{})",
            edit.label,
            groups.len()
        )
        .ok()?;
        groups.push(edit.photos);
    }
    text.push_str(body.get(last..range.end)?);
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_include_encoded_and_reference_paths_but_skip_routine_code_links() {
        for source in [
            "![image](result)",
            "[demo](<output/my image.JPEG>)",
            "[preview][file]\n\n[file]: result.webp",
            "[preview](image%2Epng)",
            "[preview](image&#46;png)",
        ] {
            assert!(candidate(source), "{source}");
        }
        for source in [
            "plain.png",
            "see [a.rs](src/a.rs)",
            "[docs](https://example.org)",
        ] {
            assert!(!candidate(source), "{source}");
        }
    }

    #[test]
    fn repeated_references_share_the_file_budget_and_excess_images_fall_back() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path();
        let mut body = String::new();
        for i in 0..=MAX_FILES {
            let name = format!("result{i}.png");
            std::fs::write(cwd.join(&name), []).unwrap();
            write!(body, "![]({name}) ![]({name}) ").unwrap();
        }
        let mut count = 0;
        let display = prepare(
            &body,
            cwd,
            7,
            |_| {
                count += 1;
                Some(count - 1)
            },
            |_| None,
        )
        .unwrap();
        assert_eq!(count, MAX_FILES);
        assert_eq!(display.groups, [(0..MAX_FILES).collect::<Vec<_>>()]);
        let excess = format!("result{MAX_FILES}.png");
        assert!(display.text.contains(&format!("[{excess}]({excess})")));
    }

    #[test]
    fn local_images_replace_only_their_own_span_and_file_links_keep_their_destinations() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("project");
        std::fs::create_dir(&cwd).unwrap();
        let external = temp.path().join("outside.BMP");
        std::fs::write(&external, []).unwrap();
        std::fs::write(cwd.join("a b.png"), []).unwrap();
        let absolute = format!("<{}>", external.to_str().unwrap().replace('\\', "/"));
        for outside in ["../outside.BMP", absolute.as_str()] {
            let body = format!(
                "前 ![示例](a%20b.png) ![外部]({outside}) 后\n\n[图][ref] and [outside]({outside}).\n\nNext\n\n[ref]: a%20b.png"
            );
            let mut reads = vec![];
            let display = prepare(
                &body,
                &cwd,
                42,
                |path| {
                    reads.push(path.canonicalize().unwrap());
                    Some(reads.len() - 1)
                },
                |_| None,
            )
            .unwrap();
            assert_eq!(
                reads,
                [
                    cwd.join("a b.png").canonicalize().unwrap(),
                    external.canonicalize().unwrap(),
                ],
                "{outside}"
            );
            assert_eq!(display.groups, [vec![0, 1], vec![0, 1]]);
            assert_eq!(
                display.text,
                format!(
                    "前 ![示例](e:gallery/42/0) 后\n\n[图][ref] and [outside]({outside}).\n\n![a b.png](e:gallery/42/1)\n\nNext\n\n[ref]: a%20b.png"
                )
            );
        }
    }

    #[test]
    fn table_previews_keep_copy_source_and_list_previews_keep_numbering() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path();
        std::fs::write(cwd.join("a.webp"), []).unwrap();
        let table = "| Image | Link |\n|---|---|\n| ![photo](a.webp) | [a](a.webp) |";
        let body = format!("{table}\n\n1. [one](a.webp)\n2. two");
        let display = prepare(&body, cwd, 42, |_| Some(0), |_| None).unwrap();
        assert_eq!(
            display.text,
            format!(
                "{table}\n\n![a.webp](e:gallery/42/0)\n\n1. [one](a.webp)  \n![a.webp](e:gallery/42/1)\n2. two"
            )
        );
        assert_eq!(
            display.tables[table],
            (
                table
                    .replace("](a.webp) | [", "](e:gallery/42/2) | [")
                    .into(),
                2
            )
        );
        assert_eq!(display.groups, [vec![0], vec![0], vec![0]]);
        let doc = markdown::to_mdast(&display.text, &markdown::ParseOptions::gfm()).unwrap();
        assert!(
            matches!(doc.children().unwrap().last(), Some(Node::List(l)) if l.children.len() == 2)
        );
    }

    #[test]
    fn missing_and_invalid_images_retain_usable_markdown_links() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path();
        std::fs::write(cwd.join("invalid.jpg"), b"not an image").unwrap();
        let body = "![](missing.png) ![bad][file] [link](missing.png)\n\n[file]: invalid.jpg";
        let display = prepare(
            body,
            cwd,
            1,
            |path| {
                assert_eq!(path.file_name().unwrap(), "invalid.jpg");
                None
            },
            |_| None,
        )
        .unwrap();
        assert!(display.groups.is_empty());
        assert_eq!(
            display.text,
            "[missing.png](missing.png) [bad][file] [link](missing.png)\n\n[file]: invalid.jpg"
        );
    }

    #[test]
    fn web_images_group_with_files_but_ordinary_urls_stay_links() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.png"), []).unwrap();
        let mut requests = vec![];
        let display = prepare("![a](a.png) ![b][ref] ![c](https://example.org/img?q=1#x) [site](https://example.org/a.png) ![failed](http://example.org/b)\n\n[ref]: https://example.org/img?q=1", dir.path(), 1, |_| Some(0), |url| {
            requests.push(url.to_string());
            (url.scheme() == "https").then_some(1)
        }).unwrap();
        assert_eq!(
            requests,
            ["https://example.org/img?q=1", "http://example.org/b"]
        );
        assert_eq!(display.groups, [vec![0, 1]]);
        assert!(
            display
                .text
                .contains("[site](https://example.org/a.png) [failed](http://example.org/b)")
        );
    }

    #[test]
    fn plain_text_code_html_network_and_non_image_links_never_request_pixels() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path();
        std::fs::write(cwd.join("sample.png"), []).unwrap();
        std::fs::write(cwd.join("file.txt"), []).unwrap();
        let body = r#"sample.png [notes](file.txt) `![code](sample.png)`

~~~md
![example](sample.png)
~~~

<img src="sample.png">

[remote](https://example.org/sample.png) [net](//server/share/sample.png)
![remote](file://server/share/sample.png) ![data](data:image/png;base64,AAAA)
![unc](%5C%5Cserver%5Cshare%5Csample.png) ![device](%5C%5C%3F%5CC%3A%5Csample.png)"#;
        assert!(
            prepare(
                body,
                cwd,
                0,
                |_| panic!("unexpected file read"),
                |_| panic!("unexpected web request")
            )
            .is_none()
        );
    }
}
