use crate::i18n::tr;
use anyhow::{Context, Result, ensure};
use e_frontend::key_mapping::{
    Action, Chord, KeyCode, KeyMapping, KeyModifiers as Mods, Platform, Profile, Scope,
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use toml_edit::{Array, DocumentMut, Item, Table, value};

#[cfg(test)]
mod tests;

pub type Field = (Scope, Action);

#[derive(Clone, Copy)]
pub struct Capture {
    pub field: Field,
    pub replace: Option<usize>,
}

pub struct Shortcuts {
    pub active: KeyMapping,
    pub draft: KeyMapping,
    pub capture: Option<Capture>,
    pub error: Option<String>,
    pub busy: bool,
    path: Option<PathBuf>,
    original: Option<String>,
    edited: String,
}

fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn parse(text: &str) -> Result<KeyMapping> {
    let map = KeyMapping::load(Profile::Desktop, text, Platform::current())
        .map_err(anyhow::Error::msg)?;
    for (scope, action) in map.entries() {
        for key in map.bindings(scope, action) {
            let command = key
                .modifiers
                .intersects(Mods::CONTROL | Mods::ALT | Mods::SUPER);
            let native = match key.code {
                KeyCode::Char(c) => {
                    !command
                        || (matches!(c, 'a' | 'c' | 'v' | 'x' | 'z' | 'y')
                            && key.modifiers.intersects(Mods::CONTROL | Mods::SUPER)
                            && !key.modifiers.contains(Mods::ALT))
                }
                KeyCode::Backspace | KeyCode::Delete | KeyCode::Insert | KeyCode::Tab => true,
                KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down => {
                    key.modifiers != Mods::ALT
                }
                KeyCode::Home | KeyCode::End => !command || key.modifiers.contains(Mods::SHIFT),
                KeyCode::F(4) => key.modifiers == Mods::ALT,
                _ => false,
            };
            ensure!(
                !native,
                "{}.{}: {key} · {}",
                scope.name(),
                action.name(),
                tr(
                    "系统或文本编辑保留键",
                    "Reserved for the system or text editing"
                )
            );
        }
    }
    Ok(map)
}

impl Shortcuts {
    pub fn new(path: Option<PathBuf>) -> Self {
        let defaults = parse("").expect("valid desktop defaults");
        let mut keys = Self {
            active: defaults.clone(),
            draft: defaults,
            path,
            original: None,
            edited: String::new(),
            capture: None,
            error: None,
            busy: false,
        };
        if let Err(e) = keys.reload() {
            keys.error = Some(e.to_string());
        }
        keys
    }
    fn path(&self) -> Result<&Path> {
        self.path.as_deref().context(tr(
            "找不到配置目录",
            "Cannot locate the configuration directory",
        ))
    }
    pub fn reload(&mut self) -> Result<()> {
        let original = read(self.path()?)?;
        let active = parse(original.as_deref().unwrap_or_default())?;
        self.active = active;
        self.original = original;
        self.discard();
        Ok(())
    }
    pub fn discard(&mut self) {
        self.edited = self.original.clone().unwrap_or_default();
        self.draft = self.active.clone();
        self.capture = None;
        self.error = None;
    }
    pub fn dirty(&self) -> bool {
        self.original.as_deref().unwrap_or_default() != self.edited
    }
    pub fn record(&mut self, capture: Capture, chord: Chord) -> Result<()> {
        let (scope, action) = capture.field;
        let mut keys = self.draft.bindings(scope, action).to_vec();
        if let Some(i) = capture.replace {
            keys[i] = chord;
        } else {
            keys.push(chord);
        }
        self.stage(capture.field, Some(&keys))
    }
    pub fn stage(&mut self, (scope, action): Field, keys: Option<&[Chord]>) -> Result<()> {
        let mut doc: DocumentMut = self.edited.parse()?;
        let mut table = doc.as_table_mut() as &mut dyn toml_edit::TableLike;
        for part in std::iter::once("desktop").chain(scope.name().split('.')) {
            if !table.contains_key(part) {
                if keys.is_none() {
                    return Ok(());
                }
                let mut child = Table::new();
                child.set_implicit(true);
                table.insert(part, Item::Table(child));
            }
            table = table
                .get_mut(part)
                .and_then(Item::as_table_like_mut)
                .context("Expected a shortcut table")?;
        }
        let name = action.name();
        if let Some(keys) = keys {
            let mut item = match keys {
                [] => value("nop"),
                [key] => value(key.config()),
                _ => value(keys.iter().map(|key| key.config()).collect::<Array>()),
            };
            if let Some(existing) = table.get_mut(&name) {
                if let (Some(old), Some(new)) = (existing.as_value(), item.as_value_mut()) {
                    *new.decor_mut() = old.decor().clone();
                }
                *existing = item;
            } else {
                table.insert(&name, item);
            }
        } else {
            table.remove(&name);
        }
        let mut edited = doc.to_string();
        if self.edited.contains("\r\n") {
            edited = edited.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        let draft = parse(&edited)?;
        self.edited = edited;
        self.draft = draft;
        self.error = None;
        Ok(())
    }
    pub fn write_request(&self) -> Result<WriteRequest> {
        Ok(WriteRequest {
            path: self.path()?.to_owned(),
            expected: self.original.clone(),
            text: self.edited.clone(),
        })
    }
    pub fn published(&mut self) {
        self.original = Some(self.edited.clone());
        self.active = self.draft.clone();
        self.error = None;
    }
    pub fn composer_hints(&self) -> [yummy_gpui::kit::SharedString; 2] {
        [false, true].map(|working| self.composer_hint(working).into())
    }
    fn composer_hint(&self, working: bool) -> String {
        use crate::i18n::action_name;
        let send = if working {
            (Scope::MessageWorking, Action::SendAsap)
        } else {
            (Scope::MessageIdle, Action::Send)
        };
        std::iter::once(send)
            .chain(working.then_some((Scope::MessageWorking, Action::SendAfterTurn)))
            .chain([(Scope::Message, Action::NewLine)])
            .filter(|&(s, a)| !self.active.bindings(s, a).is_empty())
            .map(|(s, a)| format!("{} {}", self.active.label(s, a), action_name(a)))
            .collect::<Vec<_>>()
            .join(" · ")
    }
    pub fn hint(&self, action: Action) -> String {
        self.active.label(Scope::Global, action)
    }
}

pub struct WriteRequest {
    path: PathBuf,
    expected: Option<String>,
    text: String,
}
impl WriteRequest {
    pub fn save(self) -> Result<()> {
        let dir = self.path.parent().context("key_mapping.toml")?;
        fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(self.text.as_bytes())?;
        temp.as_file().sync_all()?;
        let lock = fs::File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("key_mapping.toml.lock"))?;
        lock.try_lock()?;
        ensure!(
            read(&self.path)? == self.expected,
            "{}",
            tr(
                "快捷键文件已变更，请重新加载",
                "Shortcut file changed. Reload before saving."
            )
        );
        if self.expected.is_some() {
            temp.persist(self.path)?;
        } else {
            temp.persist_noclobber(self.path)?;
        }
        Ok(())
    }
}
