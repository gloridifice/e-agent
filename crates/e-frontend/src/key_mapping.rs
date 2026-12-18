//! Pure keyboard schema, scoped resolution and presentation. No terminal or file I/O.

use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt,
    sync::{Arc, LazyLock},
};

pub const DEFAULT_KEY_MAPPING_SOURCE: &str = include_str!("../assets/default_key_mapping.toml");

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    PrintHelp,
    EnterReadMode,
    ChooseModel,
    ToggleStartupModel,
    ChooseEffort,
    OpenSettings,
    OpenMcp,
    ResumeSession,
    QuitConversation,
    TogglePreview,
    ToggleView,
    CopyLink,
    OpenLink,
    PageUp,
    PageDown,
    NewLine,
    Paste,
    PreviewPasteFile,
    ClearOrQuit,
    CancelOrInterrupt,
    HistorySearch,
    Complete,
    ToggleMultiline,
    Send,
    SendAsap,
    SendAfterTurn,
    MoveLeft,
    MoveRight,
    MoveUp,
    MoveDown,
    MoveUpFast,
    MoveDownFast,
    MoveUpHalf,
    MoveDownHalf,
    MoveStart,
    MoveEnd,
    DeleteBackward,
    DeleteForward,
    DeleteWordBackward,
    Previous,
    Next,
    Accept,
    Cancel,
    Exit,
    CopyBlock,
    EnterItems,
    BackToBlocks,
    Confirm,
    Back,
    Close,
    PreviousQuestion,
    NextQuestion,
    PreviousOption,
    NextOption,
    ToggleOption,
    Allow,
    Deny,
    Search,
    Inspect,
    EditExposure,
    ToggleEnabled,
    Login,
    Logout,
    Reconnect,
    Refresh,
    NewConversation,
    NewTerminal,
    NewDockTerminal,
    CloseTab,
    ToggleSidebar,
    PreviousSession,
    NextSession,
    PreviousTab,
    NextTab,
    ToggleVoice,
    ZoomIn,
    ZoomOut,
    ResetZoom,
}

impl Action {
    pub fn label_key(self) -> String {
        format!("key.action.{}", self.name())
    }

    pub fn name(self) -> String {
        toml::Value::try_from(self)
            .expect("action serializes")
            .as_str()
            .unwrap()
            .to_owned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    Global,
    Message,
    MessageIdle,
    MessageWorking,
    MessageEdit,
    MessageSuggest,
    MessageSearch,
    ReadMode,
    ReadModeItem,
    FullScreen,
    History,
    Page,
    PageModel,
    PageEdit,
    PageChoice,
    PageResume,
    PageQuestion,
    PageQuestionEdit,
    Approval,
    Help,
    Mcp,
}

impl Scope {
    pub const ALL: [Self; 21] = [
        Self::Global,
        Self::Message,
        Self::MessageIdle,
        Self::MessageWorking,
        Self::MessageEdit,
        Self::MessageSuggest,
        Self::MessageSearch,
        Self::ReadMode,
        Self::ReadModeItem,
        Self::FullScreen,
        Self::History,
        Self::Page,
        Self::PageModel,
        Self::PageEdit,
        Self::PageChoice,
        Self::PageResume,
        Self::PageQuestion,
        Self::PageQuestionEdit,
        Self::Approval,
        Self::Help,
        Self::Mcp,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Message => "message",
            Self::MessageIdle => "message.idle",
            Self::MessageWorking => "message.working",
            Self::MessageEdit => "message.edit",
            Self::MessageSuggest => "message.suggest",
            Self::MessageSearch => "message.search",
            Self::ReadMode => "read_mode",
            Self::ReadModeItem => "read_mode.item",
            Self::FullScreen => "full_screen",
            Self::History => "history",
            Self::Page => "page",
            Self::PageModel => "page.model",
            Self::PageEdit => "page.edit",
            Self::PageChoice => "page.choice",
            Self::PageResume => "page.resume",
            Self::PageQuestion => "page.question",
            Self::PageQuestionEdit => "page.question.edit",
            Self::Approval => "approval",
            Self::Help => "help",
            Self::Mcp => "mcp",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Other,
}
impl Platform {
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Other
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

impl Chord {
    pub fn parse(value: &str, platform: Platform) -> Result<Self, String> {
        let mut parts: Vec<_> = value.split('-').collect();
        let name = parts.pop().ok_or("empty key")?;
        let mut modifiers = KeyModifiers::NONE;
        for modifier in parts {
            let flag = match modifier.to_ascii_lowercase().as_str() {
                "ctrl" => KeyModifiers::CONTROL,
                "alt" => KeyModifiers::ALT,
                "shift" => KeyModifiers::SHIFT,
                "super" => KeyModifiers::SUPER,
                "osmain" => {
                    if platform == Platform::Mac {
                        KeyModifiers::SUPER
                    } else {
                        KeyModifiers::CONTROL
                    }
                }
                _ => return Err(format!("unknown modifier {modifier:?}")),
            };
            if modifiers.contains(flag) {
                return Err(format!("duplicate modifier {modifier:?}"));
            }
            modifiers.insert(flag);
        }
        let lower = name.to_ascii_lowercase();
        let code = match lower.as_str() {
            "enter" => KeyCode::Enter,
            "esc" => KeyCode::Esc,
            "tab" => KeyCode::Tab,
            "space" => KeyCode::Char(' '),
            "minus" => KeyCode::Char('-'),
            "backspace" => KeyCode::Backspace,
            "delete" => KeyCode::Delete,
            "insert" => KeyCode::Insert,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "pageup" => KeyCode::PageUp,
            "pagedown" => KeyCode::PageDown,
            _ if lower.starts_with('f')
                && lower[1..]
                    .parse::<u8>()
                    .is_ok_and(|n| (1..=12).contains(&n)) =>
            {
                KeyCode::F(lower[1..].parse().unwrap())
            }
            _ if name.chars().count() == 1 && !name.chars().next().unwrap().is_control() => {
                KeyCode::Char(name.chars().next().unwrap())
            }
            _ => return Err(format!("unknown key {name:?}")),
        };
        Ok(Self::normalize(code, modifiers))
    }

    pub fn normalize(mut code: KeyCode, mut modifiers: KeyModifiers) -> Self {
        if let KeyCode::Char(c) = code {
            if c.is_ascii_uppercase() {
                code = KeyCode::Char(c.to_ascii_lowercase());
                modifiers.insert(KeyModifiers::SHIFT);
            }
        }
        if code == KeyCode::BackTab {
            code = KeyCode::Tab;
            modifiers.insert(KeyModifiers::SHIFT);
        }
        Self { code, modifiers }
    }

    pub fn config(self) -> String {
        let mut result = String::new();
        for (modifier, name) in [
            (KeyModifiers::CONTROL, "ctrl-"),
            (KeyModifiers::ALT, "alt-"),
            (KeyModifiers::SHIFT, "shift-"),
            (KeyModifiers::SUPER, "super-"),
        ] {
            if self.modifiers.contains(modifier) {
                result.push_str(name);
            }
        }
        result.push_str(&match self.code {
            KeyCode::Char('-') => "minus".into(),
            KeyCode::Char(' ') => "space".into(),
            KeyCode::Char(c) => c.to_string(),
            KeyCode::F(i) => format!("f{i}"),
            other => format!("{other:?}").to_lowercase(),
        });
        result
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyCode {
    Char(char),
    F(u8),
    Enter,
    Esc,
    Tab,
    BackTab,
    Backspace,
    Delete,
    Insert,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
}
bitflags::bitflags! {
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct KeyModifiers:u8 { const NONE=0; const CONTROL=1; const ALT=2; const SUPER=4; const SHIFT=8; }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Tui,
    Desktop,
}
impl Profile {
    fn name(self) -> &'static str {
        match self {
            Self::Tui => "tui",
            Self::Desktop => "desktop",
        }
    }
}
impl Action {
    pub fn repeatable(self) -> bool {
        matches!(
            self,
            Self::PageUp
                | Self::PageDown
                | Self::PreviousSession
                | Self::NextSession
                | Self::PreviousTab
                | Self::NextTab
                | Self::ZoomIn
                | Self::ZoomOut
                | Self::MoveUp
                | Self::MoveDown
                | Self::MoveLeft
                | Self::MoveRight
                | Self::DeleteBackward
                | Self::DeleteForward
        )
    }
}
impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (modifier, name) in [
            (KeyModifiers::CONTROL, "Ctrl+"),
            (KeyModifiers::ALT, "Alt+"),
            (KeyModifiers::SHIFT, "Shift+"),
            (KeyModifiers::SUPER, "Super+"),
        ] {
            if self.modifiers.contains(modifier) {
                f.write_str(name)?;
            }
        }
        match self.code {
            KeyCode::Char(' ') => f.write_str("Space"),
            KeyCode::Char(c) => write!(
                f,
                "{}",
                if self.modifiers.is_empty() {
                    c
                } else {
                    c.to_ascii_uppercase()
                }
            ),
            KeyCode::F(n) => write!(f, "F{n}"),
            KeyCode::Left => f.write_str("←"),
            KeyCode::Right => f.write_str("→"),
            KeyCode::Up => f.write_str("↑"),
            KeyCode::Down => f.write_str("↓"),
            _ => write!(f, "{:?}", self.code),
        }
    }
}

type Bindings = BTreeMap<Action, Vec<Chord>>;
type Scopes = BTreeMap<Scope, Bindings>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyMapping {
    source: Arc<Scopes>,
    effective: Arc<Scopes>,
    platform: Platform,
}

impl Default for KeyMapping {
    fn default() -> Self {
        static DEFAULT: LazyLock<KeyMapping> = LazyLock::new(|| {
            KeyMapping::from_user_toml_for("", Platform::current())
                .expect("valid embedded key mapping")
        });
        DEFAULT.clone()
    }
}

impl KeyMapping {
    pub fn from_user_toml(text: &str) -> Result<Self, String> {
        Self::from_user_toml_for(text, Platform::current())
    }

    pub fn from_user_toml_for(text: &str, platform: Platform) -> Result<Self, String> {
        Self::load(Profile::Tui, text, platform)
    }

    pub fn load(profile: Profile, text: &str, platform: Platform) -> Result<Self, String> {
        let mut defaults: toml::Table =
            toml::from_str(DEFAULT_KEY_MAPPING_SOURCE).expect("embedded bindings");
        let macos = defaults
            .remove("tui_macos")
            .expect("macOS TUI alternatives");
        let mut profiles = [Profile::Tui, Profile::Desktop].map(|client| {
            let map: Scopes = Scope::ALL
                .into_iter()
                .map(|s| (s, Bindings::new()))
                .collect();
            let specific = defaults.remove(client.name()).expect("client defaults");
            (client, map, specific)
        });
        for (_, map, specific) in &mut profiles {
            Self::parse_document(&defaults, platform, None, map)?;
            Self::parse_document(specific.as_table().unwrap(), platform, None, map)?;
        }
        let mut user: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut source = profiles
            .iter()
            .find(|(client, ..)| *client == profile)
            .unwrap()
            .1
            .clone();
        if profile == Profile::Tui && platform == Platform::Mac {
            let mut alternatives = Scopes::new();
            Self::parse_document(
                macos.as_table().unwrap(),
                platform,
                Some(&source),
                &mut alternatives,
            )?;
            for (scope, bindings) in alternatives {
                for (action, keys) in bindings {
                    source
                        .entry(scope)
                        .or_default()
                        .entry(action)
                        .or_default()
                        .extend(keys);
                }
            }
        }
        let mut overrides = Scopes::new();
        for (client, schema, _) in &profiles {
            if let Some(value) = user.remove(client.name()) {
                let table = value
                    .as_table()
                    .ok_or_else(|| format!("{}: expected scope tables", client.name()))?;
                let mut fields = Scopes::new();
                Self::parse_document(table, platform, Some(schema), &mut fields)
                    .map_err(|error| format!("{}.{error}", client.name()))?;
                if *client == profile {
                    overrides = fields;
                }
            }
        }
        let mut common = Scopes::new();
        Self::parse_document(&user, platform, None, &mut common)?;
        for (scope, bindings) in common {
            for (action, keys) in bindings {
                if let Some(slot) = source.get_mut(&scope).and_then(|map| map.get_mut(&action)) {
                    *slot = keys;
                } else if !profiles
                    .iter()
                    .any(|(_, map, _)| map[&scope].contains_key(&action))
                {
                    return Err(format!(
                        "{}.{}: action is not available in this scope",
                        scope.name(),
                        action.name()
                    ));
                }
            }
        }
        for (scope, bindings) in overrides {
            source.entry(scope).or_default().extend(bindings);
        }
        let mut effective = source.clone();
        for scope in [Scope::MessageIdle, Scope::MessageWorking] {
            let mut bindings = source[&Scope::Message].clone();
            bindings.extend(source[&Scope::MessageEdit].clone());
            bindings.extend(source[&scope].clone());
            effective.insert(scope, bindings);
        }
        if profile == Profile::Tui {
            let mut suggest = source[&Scope::Message].clone();
            suggest.remove(&Action::CancelOrInterrupt);
            suggest.extend(
                source[&Scope::MessageEdit]
                    .iter()
                    .filter(|(a, _)| !matches!(a, Action::MoveUp | Action::MoveDown))
                    .map(|(a, b)| (*a, b.clone())),
            );
            suggest.extend(source[&Scope::MessageSuggest].clone());
            effective.insert(Scope::MessageSuggest, suggest);
            let mut search = source[&Scope::MessageSearch].clone();
            for action in [Action::Paste, Action::ClearOrQuit] {
                search.insert(action, source[&Scope::Message][&action].clone());
            }
            effective.insert(Scope::MessageSearch, search);
            let mut items = source[&Scope::ReadMode].clone();
            items.remove(&Action::EnterItems);
            items.extend(source[&Scope::ReadModeItem].clone());
            effective.insert(Scope::ReadModeItem, items);
            let mut history = source[&Scope::FullScreen].clone();
            history.extend(source[&Scope::History].clone());
            effective.insert(Scope::History, history);
            let mut help = source[&Scope::FullScreen].clone();
            help.remove(&Action::Exit);
            help.extend(source[&Scope::Help].clone());
            effective.insert(Scope::Help, help);
            let mut model = source[&Scope::Page].clone();
            model.extend(source[&Scope::PageModel].clone());
            effective.insert(Scope::PageModel, model);
        }
        let result = Self {
            source: Arc::new(source),
            effective: Arc::new(effective),
            platform,
        };
        result.validate()?;
        Ok(result)
    }

    fn parse_document(
        table: &toml::Table,
        platform: Platform,
        schema: Option<&Scopes>,
        out: &mut Scopes,
    ) -> Result<(), String> {
        fn visit(
            table: &toml::Table,
            prefix: &str,
            platform: Platform,
            schema: Option<&Scopes>,
            out: &mut Scopes,
        ) -> Result<(), String> {
            for (name, value) in table {
                let path = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}.{name}")
                };
                if path == "message.convert_paste_file" {
                    continue;
                }
                if let Some(table) = value.as_table() {
                    if !Scope::ALL.iter().any(|s| {
                        s.name() == path && schema.is_none_or(|fields| !fields[s].is_empty())
                    }) {
                        return Err(format!("{path}: unknown scope"));
                    }
                    visit(table, &path, platform, schema, out)?;
                    continue;
                }
                let scope = Scope::ALL
                    .into_iter()
                    .find(|s| s.name() == prefix)
                    .ok_or_else(|| format!("{path}: expected a scope table"))?;
                let action: Action = toml::Value::String(name.clone())
                    .try_into()
                    .map_err(|_| format!("{path}: unknown action"))?;
                if schema.is_some_and(|s| !s.get(&scope).is_some_and(|b| b.contains_key(&action))) {
                    return Err(format!("{path}: action is not available in this scope"));
                }
                let values: Vec<&str> = match value {
                    toml::Value::String(s) => vec![s],
                    toml::Value::Array(a) => a
                        .iter()
                        .map(|v| {
                            v.as_str()
                                .ok_or_else(|| format!("{path}: expected a string array"))
                        })
                        .collect::<Result<_, _>>()?,
                    _ => return Err(format!("{path}: expected a key string or string array")),
                };
                let mut chords = Vec::new();
                for value in &values {
                    if *value == "nop" {
                        if values.len() != 1 {
                            return Err(format!("{path}: nop cannot be combined with keys"));
                        }
                    } else {
                        let chord =
                            Chord::parse(value, platform).map_err(|e| format!("{path}: {e}"))?;
                        if !chords.contains(&chord) {
                            chords.push(chord);
                        }
                    }
                }
                out.entry(scope).or_default().insert(action, chords);
            }
            Ok(())
        }
        visit(table, "", platform, schema, out)
    }

    fn binding_path(&self, scope: Scope, action: Action) -> String {
        let inherited =
            if scope == Scope::PageModel && self.source[&Scope::Page].contains_key(&action) {
                Some(Scope::Page)
            } else if matches!(scope, Scope::History | Scope::Help)
                && self.source[&Scope::FullScreen].contains_key(&action)
            {
                Some(Scope::FullScreen)
            } else {
                [Scope::Message, Scope::MessageEdit, Scope::ReadMode]
                    .into_iter()
                    .find(|candidate| self.source[candidate].contains_key(&action))
            };
        let owner = self.source[&scope]
            .contains_key(&action)
            .then_some(scope)
            .or(inherited)
            .expect("effective bindings have a source owner");
        format!("{}.{}", owner.name(), action.name())
    }

    fn validate(&self) -> Result<(), String> {
        for (&scope, bindings) in self.effective.iter() {
            let mut seen: Vec<(Chord, String)> = Vec::new();
            for (&action, chords) in bindings {
                let path = self.binding_path(scope, action);
                for &chord in chords {
                    if let Some((_, other)) = seen.iter().find(|(c, _)| *c == chord) {
                        return Err(format!("{path} conflicts with {other}: {chord}"));
                    }
                    seen.push((chord, path.clone()));
                    if scope != Scope::Global {
                        for (&global, keys) in &self.source[&Scope::Global] {
                            if !Self::global_is_active(scope, global) {
                                continue;
                            }
                            if scope == Scope::Help
                                && action == Action::Close
                                && global == Action::PrintHelp
                            {
                                continue;
                            }
                            if keys.contains(&chord) {
                                return Err(format!(
                                    "{path} conflicts with global.{}: {chord}",
                                    global.name()
                                ));
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn global_is_active(scope: Scope, action: Action) -> bool {
        !(matches!(
            scope,
            Scope::ReadMode
                | Scope::ReadModeItem
                | Scope::FullScreen
                | Scope::History
                | Scope::Help
                | Scope::Mcp
                | Scope::Approval
        ) && matches!(action, Action::PageUp | Action::PageDown))
    }

    pub fn resolve_stack(&self, scopes: &[Scope], key: &Chord) -> Option<Action> {
        scopes.iter().find_map(|&scope| self.resolve(scope, key))
    }

    pub fn resolve_global(&self, scope: Scope, key: &Chord) -> Option<Action> {
        self.resolve(Scope::Global, key)
            .filter(|&action| Self::global_is_active(scope, action))
    }

    pub fn resolve(&self, scope: Scope, key: &Chord) -> Option<Action> {
        self.effective
            .get(&scope)?
            .iter()
            .find_map(|(&action, keys)| keys.contains(key).then_some(action))
    }

    pub fn bindings(&self, scope: Scope, action: Action) -> &[Chord] {
        self.effective
            .get(&scope)
            .and_then(|b| b.get(&action))
            .map_or(&[], Vec::as_slice)
    }
    pub fn label(&self, scope: Scope, action: Action) -> String {
        self.effective
            .get(&scope)
            .and_then(|b| b.get(&action))
            .filter(|v| !v.is_empty())
            .map(|keys| {
                keys.iter()
                    .map(|k| {
                        let label = k.to_string();
                        if self.platform == Platform::Mac {
                            label.replace("Super+", "⌘").replace("Alt+", "⌥")
                        } else {
                            label
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" / ")
            })
            .unwrap_or_else(|| "—".into())
    }

    pub fn entries(&self) -> impl Iterator<Item = (Scope, Action)> + '_ {
        self.source
            .iter()
            .flat_map(|(&scope, actions)| actions.keys().map(move |&action| (scope, action)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mac_terminal_alternatives_are_defaults_not_aliases() {
        let load = |profile, text| KeyMapping::load(profile, text, Platform::Mac).unwrap();
        let global = |mapping: &KeyMapping, key| {
            mapping.resolve(Scope::Global, &Chord::parse(key, Platform::Mac).unwrap())
        };
        let tui = load(Profile::Tui, "");
        let desktop = load(Profile::Desktop, "");
        assert_eq!(global(&tui, "ctrl-l"), Some(Action::ChooseModel));
        assert_eq!(global(&tui, "super-l"), Some(Action::ChooseModel));
        assert_eq!(global(&desktop, "ctrl-l"), None);
        assert_eq!(global(&desktop, "super-l"), Some(Action::ChooseModel));
        let custom = load(
            Profile::Tui,
            "[global]\nchoose_model='f1'\n[tui.global]\nchoose_effort='ctrl-l'",
        );
        assert_eq!(global(&custom, "ctrl-l"), Some(Action::ChooseEffort));
        assert_eq!(global(&custom, "super-l"), None);
        assert_eq!(global(&custom, "f1"), Some(Action::ChooseModel));
    }

    #[test]
    fn overrides_replace_common_values_without_cross_client_collisions() {
        let text = "[global]\ntoggle_preview='osmain-p'\nnew_conversation='ctrl-n'\n[tui.global]\nchoose_effort=[]\n[desktop.global]\ntoggle_preview='alt-.'\n[message]\nconvert_paste_file=1";
        let load = |client, text| KeyMapping::load(client, text, Platform::Other);
        let tui = load(Profile::Tui, text).unwrap();
        let desktop = load(Profile::Desktop, text).unwrap();
        assert_eq!(tui.label(Scope::Global, Action::TogglePreview), "Ctrl+P");
        assert_eq!(desktop.label(Scope::Global, Action::TogglePreview), "Alt+.");
        assert_eq!(tui.label(Scope::Global, Action::ChooseEffort), "—");
        assert_eq!(desktop.label(Scope::Global, Action::ChooseEffort), "Ctrl+E");
        let conflict = "[desktop.global]\nnew_conversation='ctrl-enter'";
        assert!(load(Profile::Tui, conflict).is_ok());
        let error = load(Profile::Desktop, conflict).unwrap_err();
        assert!(error.contains("global.new_conversation") && error.contains("message.idle.send"));
        for bad in [
            "[desktop.global]\nresume_session='esc'",
            "[tui.global]\nclose_tab='esc'",
            "[desktop.foo]",
            "[desktop.message]\nnew_line=['nop','enter']",
        ] {
            assert!(load(Profile::Desktop, bad).is_err(), "{bad}");
        }
    }
}
