use super::{Item, ReadImage, ToolDetail, tr};
use std::{fs, io, path::Path};

const PHOTOS: [(&str, &[u8]); 6] = [
    (
        "train.jpg",
        include_bytes!("../../assets/gallery/train.jpg"),
    ),
    (
        "beacon.webp",
        include_bytes!("../../assets/gallery/beacon.webp"),
    ),
    ("moon.png", include_bytes!("../../assets/gallery/moon.png")),
    (
        "tower.jpg",
        include_bytes!("../../assets/gallery/tower.jpg"),
    ),
    ("sail.gif", include_bytes!("../../assets/gallery/sail.gif")),
    (
        "cabin.webp",
        include_bytes!("../../assets/gallery/cabin.webp"),
    ),
];

#[derive(Default)]
pub(super) struct Samples(Option<tempfile::TempDir>);

impl Samples {
    fn directory(&mut self) -> io::Result<&Path> {
        let dir = match &mut self.0 {
            Some(dir) => dir,
            slot @ None => {
                let dir = tempfile::tempdir()?;
                for (name, bytes) in PHOTOS {
                    fs::write(dir.path().join(name), bytes)?;
                }
                slot.insert(dir)
            }
        };
        Ok(dir.path())
    }

    pub(super) fn reply(&mut self, items: &mut Vec<Item>, input: &str) {
        let prompt = if items.is_empty() {
            tr(
                "把这组旅行插画排在一起，看看效果。",
                "Show the travel illustrations together.",
            )
        } else {
            input
        };
        items.push(Item::submitted(prompt.into()));
        let text = match self.show(items, input.trim()) {
            Ok(text) => text,
            Err(error) => format!(
                "{}: {error}",
                tr("样图准备失败", "Could not prepare samples")
            ),
        };
        items.push(Item::Answer(text.into()));
    }

    fn show(&mut self, items: &mut Vec<Item>, input: &str) -> io::Result<String> {
        let help = tr(
            "发送 **1–6** 切换图片数量，发送 **异常** 测试跳过缺失或超限的图片，发送 **卸载** 追加长消息。",
            "Send **1–6** to choose a count, **errors** for missing and oversized files, or **unload** to append a long message.",
        );
        match input {
            "卸载" | "unload" => {
                let mut report = String::from("```text\n");
                for i in 1..=144 {
                    let (name, _) = PHOTOS[(i - 1) % PHOTOS.len()];
                    report.push_str(&format!("{i:03}  {name:<12}  OK\n"));
                }
                report.push_str(tr(
                    "```\n\n向上滚动查看：较远的图片已卸载，只保留读取记录。发送 **6** 可重新读图。",
                    "```\n\nScroll up to check that distant images are gone but their tool rows remain. Send **6** to read them again.",
                ));
                Ok(report)
            }
            "异常" | "errors" => {
                let dir = self.directory()?;
                let oversized = dir.join("oversized.jpg");
                fs::copy(dir.join("train.jpg"), &oversized)?;
                fs::File::options()
                    .write(true)
                    .open(oversized)?
                    .set_len(21 * 1024 * 1024)?;
                for name in ["missing.png", "train.jpg", "oversized.jpg"] {
                    read(items, dir, name);
                }
                Ok(tr(
                    "三次读取中，只有 **train.jpg** 应显示预览。",
                    "Only **train.jpg** should be visible after these three reads.",
                )
                .into())
            }
            _ => {
                if let Ok(count @ 1..=6) = input.parse::<usize>() {
                    let dir = self.directory()?;
                    for (name, _) in &PHOTOS[..count] {
                        read(items, dir, name);
                    }
                    let hint = tr(
                        "点击图片放大，悬停后可复制原图。",
                        "Click to zoom or hover to copy the full image.",
                    );
                    Ok(format!("{hint}\n\n{help}"))
                } else {
                    Ok(help.into())
                }
            }
        }
    }
}

fn read(items: &mut Vec<Item>, dir: &Path, name: &str) {
    let image = ReadImage {
        id: items.len() as u64,
        path: dir.join(name).to_string_lossy().into_owned(),
    };
    items.push(Item::Tool {
        label: format!("Read {name}"),
        detail: ToolDetail {
            raw: name.into(),
            images: [image].into(),
            succeeded: true,
            ..Default::default()
        },
        timing: Default::default(),
        snapshot: None,
    });
}
