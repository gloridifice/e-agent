use crate::i18n::tr;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::Arc,
};

pub const LIMIT: usize = 32;
const HEADER: &str = "Attachments:\n";

pub struct File {
    /// A display name only for memory-backed pastes.
    pub path: PathBuf,
    pub clipboard: Option<Arc<[u8]>>,
    pub bytes: u64,
    pub lines: Option<usize>,
    pub image: bool,
}

pub fn image_format(format: image::ImageFormat) -> bool {
    use image::ImageFormat::*;
    matches!(format, Png | Jpeg | WebP | Gif | Bmp)
}

impl File {
    pub fn paste(data: Vec<u8>, lines: Option<usize>) -> Result<Arc<Self>, String> {
        let image = lines.is_none();
        let bytes = data.len() as u64;
        if bytes > e_runtime::remote_resources::MAX_RESOURCE_BYTES
            || (!image && bytes > 8 * 1024 * 1024)
        {
            return Err(tr("粘贴内容过大", "Paste too large").into());
        }
        Ok(Arc::new(Self {
            path: if image { "clipboard.png" } else { "paste.txt" }.into(),
            clipboard: Some(data.into()),
            bytes,
            lines,
            image,
        }))
    }

    pub fn supports_preview(&self) -> bool {
        self.image || self.text_candidate()
    }

    pub fn text_candidate(&self) -> bool {
        if self.image {
            return false;
        }
        const TEXT: &str = "txt md markdown mdx rst log csv tsv json jsonl jsonc yaml yml toml \
            ini cfg conf env xml svg html htm css scss less sql rs py pyi js mjs cjs jsx ts tsx \
            vue svelte go c h cc cpp hpp cs java kt swift rb php lua dart sh bash zsh bat cmd ps1 \
            diff patch tex lock gitignore gradle r scala zig ex exs clj hs m mm psm1";
        self.lines.is_some()
            || self.path.extension().is_none_or(|ext| {
                ext.to_str().is_some_and(|ext| {
                    TEXT.split_ascii_whitespace()
                        .any(|t| ext.eq_ignore_ascii_case(t))
                })
            })
    }

    pub fn text_chunk(&self, offset: u64) -> Option<String> {
        self.read_text(offset, 8192)
    }

    pub fn full_text(&self) -> Option<String> {
        self.read_text(0, self.bytes)
    }

    fn read_text(&self, offset: u64, limit: u64) -> Option<String> {
        use std::io::{Read, Seek, SeekFrom};
        let remaining = self.bytes.checked_sub(offset)?;
        let length = remaining.min(limit);
        let mut buf = Vec::new();
        if let Some(bytes) = &self.clipboard {
            let start = offset as usize;
            buf.extend_from_slice(bytes.get(start..start + length as usize)?);
        } else {
            let mut file = std::fs::File::open(&self.path).ok()?;
            let meta = file.metadata().ok()?;
            if !meta.is_file() || meta.len() != self.bytes {
                return None;
            }
            file.seek(SeekFrom::Start(offset)).ok()?;
            file.take(length).read_to_end(&mut buf).ok()?;
            if buf.len() as u64 != length {
                return None;
            }
        }
        if buf.contains(&0) {
            return None;
        }
        // Resume at the first incomplete scalar, not at the end of the read buffer.
        if let Err(e) = std::str::from_utf8(&buf) {
            if e.error_len().is_some() || buf.len() as u64 == remaining {
                return None;
            }
            buf.truncate(e.valid_up_to());
        }
        String::from_utf8(buf).ok()
    }

    pub fn upload_source(&self) -> e_runtime::remote_resources::UploadSource {
        use e_runtime::remote_resources::UploadSource;
        match &self.clipboard {
            Some(bytes) => UploadSource::Bytes(bytes.clone()),
            None => UploadSource::File(self.path.clone()),
        }
    }

    pub fn inspect(path: PathBuf, lines: Option<usize>) -> Result<Arc<Self>, String> {
        if !path.is_absolute()
            || path
                .to_str()
                .is_none_or(|p| p.chars().any(char::is_control))
        {
            return Err(tr("附件路径无效", "Invalid attachment path").into());
        }
        let meta = path
            .metadata()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if !meta.is_file() {
            return Err(tr("只能添加文件", "Only files can be attached").into());
        }
        let image = image::ImageFormat::from_path(&path).is_ok_and(image_format);
        Ok(Arc::new(Self {
            path,
            clipboard: None,
            bytes: meta.len(),
            lines,
            image,
        }))
    }
}

#[derive(Clone, Default)]
pub struct Draft {
    pub imports: BTreeMap<u64, std::rc::Rc<()>>,
    pub files: BTreeMap<u64, Option<Arc<File>>>,
    pub next: u64,
    pub hover: Option<u64>,
}

impl Draft {
    pub(crate) fn cards(&self) -> Vec<Card> {
        self.files
            .iter()
            .filter_map(|(&id, file)| {
                let file = file.as_ref()?;
                Some(Card {
                    id,
                    path: file.path.clone(),
                    file: Some(file.clone()),
                })
            })
            .collect()
    }

    pub fn message(&self, body: &str) -> Option<String> {
        if self.files.is_empty() {
            return Some(body.to_owned());
        }
        let mut text = body.to_owned();
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(HEADER);
        for (i, (id, file)) in self.files.iter().enumerate() {
            let file = file.as_ref()?;
            if file.clipboard.is_some() {
                return None;
            }
            if i > 0 {
                text.push('\n');
            }
            text.push_str(&format!(
                "[#{id}] {}",
                serde_json::to_string(&file.path).ok()?
            ));
        }
        Some(text)
    }
}

pub type Receipts = HashMap<String, Vec<Option<usize>>>;
pub type History = HashMap<String, Vec<Card>>;

#[derive(Clone)]
pub struct Card {
    pub id: u64,
    pub path: PathBuf,
    pub file: Option<Arc<File>>,
}

pub fn split(text: &str) -> Option<(&str, &str)> {
    text.rsplit_once("\n\nAttachments:\n")
        .or_else(|| text.strip_prefix(HEADER).map(|paths| ("", paths)))
}

fn fingerprint(mapping: &str) -> String {
    use std::fmt::Write;
    let mut key = String::with_capacity(64);
    for byte in Sha256::digest(mapping.as_bytes()) {
        let _ = write!(key, "{byte:02x}");
    }
    key
}

pub fn remember(draft: &Draft, text: &str, receipts: &mut Receipts, history: &mut History) {
    if draft.files.is_empty() {
        return;
    }
    let Some((_, mapping)) = split(text) else {
        return;
    };
    let cards = draft.cards();
    let lines = cards
        .iter()
        .map(|card| card.file.as_ref().and_then(|file| file.lines))
        .collect();
    receipts.insert(fingerprint(mapping), lines);
    history.insert(mapping.to_owned(), cards);
}

// Never use a path from transcript text for filesystem I/O without a local receipt.
pub fn receipt<'a>(mapping: &str, receipts: &'a Receipts) -> Option<&'a [Option<usize>]> {
    receipts.get(&fingerprint(mapping)).map(Vec::as_slice)
}

pub fn restore(mapping: &str, lines: &[Option<usize>]) -> Option<Vec<Card>> {
    if lines.len() > LIMIT || mapping.lines().count() != lines.len() {
        return None;
    }
    mapping
        .lines()
        .zip(lines)
        .map(|(entry, &lines)| {
            let (id, quoted) = entry.strip_prefix("[#")?.split_once("] ")?;
            let path: PathBuf = serde_json::from_str(quoted).ok()?;
            let file = File::inspect(path.clone(), lines).ok();
            Some(Card {
                id: id.parse().ok()?,
                path,
                file,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_resumes_at_a_split_scalar_without_reading_the_invalid_tail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.md");
        let text = format!("{}🌊岸{}", "a".repeat(8191), "b".repeat(8200));
        std::fs::write(&path, format!("{text}\0")).unwrap();
        for file in [
            File::inspect(path, None).unwrap(),
            File::paste(format!("{text}\0").into_bytes(), Some(1)).unwrap(),
        ] {
            let first = file.text_chunk(0).unwrap();
            let next = file.text_chunk(first.len() as u64).unwrap();
            assert_eq!(format!("{first}{next}"), text[..16383]);
            assert!(file.text_chunk(16383).is_none());
        }
        let truncated = File::paste(vec![0xe4, 0xb8], Some(1)).unwrap();
        assert!(truncated.text_chunk(0).is_none());
    }

    #[test]
    fn repeated_references_and_attachment_only_sends_reopen_only_local_mappings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("日志 file.txt");
        std::fs::write(&path, "hello").unwrap();
        let mut draft = Draft::default();
        draft.files.insert(3, None);
        assert!(draft.message("[#3]").is_none());
        draft
            .files
            .insert(3, Some(File::inspect(path.clone(), Some(1)).unwrap()));
        let mut receipts = Receipts::new();
        for body in ["", "see [#3] then [#3]"] {
            let wire = draft.message(body).unwrap();
            let (prompt, mapping) = split(&wire).unwrap();
            assert_eq!(prompt, body);
            assert_eq!(mapping.lines().count(), 1);
            assert!(mapping.starts_with("[#3] \""));
            remember(&draft, &wire, &mut receipts, &mut History::new());
            let cards = restore(mapping, receipt(mapping, &receipts).unwrap()).unwrap();
            assert_eq!(cards[0].path, path);
            assert_eq!(cards[0].file.as_ref().unwrap().lines, Some(1));
            assert!(receipt(&mapping.replace("file.txt", "other.txt"), &receipts).is_none());
        }
        std::fs::remove_file(path).unwrap();
        let wire = draft.message("").unwrap();
        let (_, mapping) = split(&wire).unwrap();
        assert!(
            restore(mapping, receipt(mapping, &receipts).unwrap()).unwrap()[0]
                .file
                .is_none()
        );
    }
}
