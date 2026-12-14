//! Crossterm event adapter for the shared mapping engine.
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use e_frontend::key_mapping::{self as shared, KeyCode as Code, KeyModifiers as Mods};
pub use shared::{Action, Chord, Platform, Scope, DEFAULT_KEY_MAPPING_SOURCE};

fn chord(key: &KeyEvent) -> Option<Chord> {
    if key.kind == KeyEventKind::Release
        || key
            .modifiers
            .intersects(KeyModifiers::HYPER | KeyModifiers::META)
    {
        return None;
    }
    let mut modifiers = Mods::NONE;
    for (native, flag) in [
        (KeyModifiers::CONTROL, Mods::CONTROL),
        (KeyModifiers::ALT, Mods::ALT),
        (KeyModifiers::SUPER, Mods::SUPER),
        (KeyModifiers::SHIFT, Mods::SHIFT),
    ] {
        modifiers.set(flag, key.modifiers.contains(native));
    }
    let code = match key.code {
        KeyCode::Char(c) => Code::Char(c),
        KeyCode::F(n) => Code::F(n),
        KeyCode::Enter => Code::Enter,
        KeyCode::Esc => Code::Esc,
        KeyCode::Tab => Code::Tab,
        KeyCode::BackTab => Code::BackTab,
        KeyCode::Backspace => Code::Backspace,
        KeyCode::Delete => Code::Delete,
        KeyCode::Insert => Code::Insert,
        KeyCode::Left => Code::Left,
        KeyCode::Right => Code::Right,
        KeyCode::Up => Code::Up,
        KeyCode::Down => Code::Down,
        KeyCode::Home => Code::Home,
        KeyCode::End => Code::End,
        KeyCode::PageUp => Code::PageUp,
        KeyCode::PageDown => Code::PageDown,
        _ => return None,
    };
    Some(Chord::normalize(code, modifiers))
}
pub fn text_character(key: &KeyEvent) -> Option<char> {
    if key.kind == KeyEventKind::Release
        || key.modifiers.intersects(
            KeyModifiers::CONTROL
                | KeyModifiers::ALT
                | KeyModifiers::SUPER
                | KeyModifiers::HYPER
                | KeyModifiers::META,
        )
    {
        return None;
    }
    match key.code {
        KeyCode::Char(c) if !c.is_control() => Some(c),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MappedKey {
    Command(Action),
    Text(char),
    MarkModel(char),
    SelectModel(char),
    Unbound,
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct KeyMapping(shared::KeyMapping);
impl KeyMapping {
    pub fn from_user_toml(text: &str) -> Result<Self, String> {
        shared::KeyMapping::from_user_toml(text).map(Self)
    }
    pub fn from_user_toml_for(text: &str, platform: Platform) -> Result<Self, String> {
        shared::KeyMapping::from_user_toml_for(text, platform).map(Self)
    }
    pub fn resolve_global(&self, scope: Scope, key: &KeyEvent) -> Option<Action> {
        self.0.resolve_global(scope, &chord(key)?)
    }
    pub fn resolve(&self, scope: Scope, key: &KeyEvent) -> Option<Action> {
        self.0.resolve(scope, &chord(key)?)
    }
    pub fn label(&self, scope: Scope, action: Action) -> String {
        self.0.label(scope, action)
    }
    pub fn entries(&self) -> impl Iterator<Item = (Scope, Action)> + '_ {
        self.0.entries()
    }
    pub fn input(&self, scope: Scope, key: &KeyEvent) -> MappedKey {
        self.resolve(scope, key)
            .map(MappedKey::Command)
            .or_else(|| text_character(key).map(MappedKey::Text))
            .unwrap_or(MappedKey::Unbound)
    }

    pub fn model_letter_available(&self, letter: char) -> bool {
        self.model_letter_available_in(Scope::Page, letter)
    }

    pub(crate) fn model_letter_available_in(&self, scope: Scope, letter: char) -> bool {
        letter.is_ascii_lowercase()
            && [KeyModifiers::NONE, KeyModifiers::SHIFT]
                .into_iter()
                .all(|modifiers| {
                    let key = KeyEvent::new(KeyCode::Char(letter), modifiers);
                    self.resolve(scope, &key).is_none()
                        && self.resolve_global(scope, &key).is_none()
                })
    }

    pub fn model_input(&self, key: &KeyEvent) -> MappedKey {
        self.model_input_for(Scope::Page, key)
    }

    pub(crate) fn model_input_for(&self, scope: Scope, key: &KeyEvent) -> MappedKey {
        if let Some(chord) = chord(key) {
            if let Code::Char(letter) = chord.code {
                if self.model_letter_available_in(scope, letter) {
                    if chord.modifiers == Mods::SHIFT {
                        return MappedKey::MarkModel(letter);
                    }
                    if chord.modifiers.is_empty() {
                        return MappedKey::SelectModel(letter);
                    }
                }
            }
        }
        self.input(scope, key)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }
    #[test]
    fn key_mapping_model_letters_respect_chords_and_effective_bindings() {
        let map = KeyMapping::default();
        for (character, modifiers) in [
            ('A', KeyModifiers::NONE),
            ('A', KeyModifiers::SHIFT),
            ('a', KeyModifiers::SHIFT),
        ] {
            assert_eq!(
                map.model_input(&key(KeyCode::Char(character), modifiers)),
                MappedKey::MarkModel('a')
            );
        }
        assert_eq!(
            map.model_input(&key(KeyCode::Char('a'), KeyModifiers::NONE)),
            MappedKey::SelectModel('a')
        );
        for letter in "hjklq".chars() {
            assert!(!map.model_letter_available(letter));
            assert_eq!(
                map.model_input(&key(KeyCode::Char(letter), KeyModifiers::SHIFT)),
                MappedKey::Text(letter)
            );
        }
        for modifiers in [
            KeyModifiers::CONTROL,
            KeyModifiers::ALT,
            KeyModifiers::SUPER,
            KeyModifiers::SHIFT | KeyModifiers::CONTROL,
        ] {
            assert_eq!(
                map.model_input(&key(KeyCode::Char('a'), modifiers)),
                MappedKey::Unbound
            );
        }
        for character in ['中', 'é', '1'] {
            assert!(!matches!(
                map.model_input(&key(KeyCode::Char(character), KeyModifiers::SHIFT)),
                MappedKey::MarkModel(_) | MappedKey::SelectModel(_)
            ));
        }
        let mut release = key(KeyCode::Char('A'), KeyModifiers::SHIFT);
        release.kind = KeyEventKind::Release;
        assert_eq!(map.model_input(&release), MappedKey::Unbound);
        let custom = KeyMapping::from_user_toml("[page]\nmove_down='nop'\nconfirm='a'\nback='shift-b'\n[global]\ntoggle_preview='c'\nchoose_model='shift-d'").unwrap();
        assert!(custom.model_letter_available('j'));
        for letter in "abcd".chars() {
            assert!(!custom.model_letter_available(letter));
        }
        assert_eq!(
            custom.model_input(&key(KeyCode::Char('a'), KeyModifiers::NONE)),
            MappedKey::Command(Action::Confirm)
        );
        assert_eq!(
            map.input(Scope::Page, &key(KeyCode::Char('a'), KeyModifiers::NONE)),
            MappedKey::Text('a')
        );
    }

    #[test]
    fn key_mapping_defaults_and_platforms() {
        for platform in [Platform::Mac, Platform::Other] {
            let map = KeyMapping::from_user_toml_for("", platform).unwrap();
            let modifier = if platform == Platform::Mac {
                KeyModifiers::SUPER
            } else {
                KeyModifiers::CONTROL
            };
            assert_eq!(
                map.resolve(Scope::Global, &key(KeyCode::Char('r'), modifier)),
                Some(Action::EnterReadMode)
            );
            assert_eq!(
                map.resolve(
                    Scope::Global,
                    &key(KeyCode::Char('r'), modifier | KeyModifiers::SHIFT)
                ),
                None
            );
            assert_eq!(
                map.resolve(Scope::ReadModeItem, &key(KeyCode::Esc, KeyModifiers::NONE)),
                Some(Action::Exit)
            );
        }
    }
    #[test]
    fn key_mapping_overlay_disable_and_conflicts() {
        let map = KeyMapping::from_user_toml_for(
            "[global]\nchoose_model='f1'\n[read_mode.item]\nmove_up='nop'",
            Platform::Other,
        )
        .unwrap();
        assert_eq!(
            map.resolve(
                Scope::Global,
                &key(KeyCode::Char('l'), KeyModifiers::CONTROL)
            ),
            None
        );
        assert_eq!(
            map.resolve(Scope::Global, &key(KeyCode::F(1), KeyModifiers::NONE)),
            Some(Action::ChooseModel)
        );
        assert_eq!(
            map.resolve(Scope::ReadModeItem, &key(KeyCode::Up, KeyModifiers::NONE)),
            None
        );
        assert_eq!(
            map.resolve(Scope::ReadMode, &key(KeyCode::Up, KeyModifiers::NONE)),
            Some(Action::MoveUp)
        );
        for invalid in [
            "[global]\nchoose_model='osmain-h'",
            "[read_mode]\ncopy_block='osmain-h'",
            "[bad]",
            "[message]\nsend='enter'",
            "[global]\nprint_help=['nop','f1']",
            "[message]\npaste=123",
        ] {
            assert!(KeyMapping::from_user_toml(invalid).is_err(), "{invalid}");
        }
    }
    #[test]
    fn key_mapping_conflicts_report_editable_source_paths() {
        let error = KeyMapping::from_user_toml("[message]\npaste='up'").unwrap_err();
        assert!(error.contains("message.paste"));
        assert!(error.contains("message.edit.move_up"));
        assert!(!error.contains("message.idle.move_up"));
    }

    #[test]
    fn history_scope_keeps_toggle_and_navigation_overrides() {
        let conflict = KeyMapping::from_user_toml_for(
            "[full_screen]\nmove_down='x'\n[history]\ntoggle_view='x'",
            Platform::Other,
        )
        .unwrap_err();
        assert!(conflict.contains("history.toggle_view"));
        assert!(conflict.contains("full_screen.move_down"));

        let mapping = KeyMapping::from_user_toml_for(
            "[full_screen]\nexit='nop'\nmove_down='x'\n[history]\ntoggle_view='tab'",
            Platform::Other,
        )
        .unwrap();
        assert_eq!(
            mapping.resolve(Scope::History, &key(KeyCode::Char('x'), KeyModifiers::NONE)),
            Some(Action::MoveDown)
        );
        assert_eq!(
            mapping.resolve(Scope::History, &key(KeyCode::Tab, KeyModifiers::NONE)),
            Some(Action::ToggleView)
        );
        assert_eq!(
            mapping.resolve(Scope::History, &key(KeyCode::Char('q'), KeyModifiers::NONE)),
            None
        );
        assert_eq!(mapping.label(Scope::History, Action::Exit), "—");
        assert!(mapping
            .entries()
            .any(|(_, action)| action.name() == "toggle_view"));
    }

    #[test]
    fn key_mapping_normalizes_shift_and_rejects_release() {
        let map = KeyMapping::default();
        assert_eq!(
            map.resolve(
                Scope::Approval,
                &key(KeyCode::Char('Y'), KeyModifiers::NONE)
            ),
            Some(Action::Allow)
        );
        assert_eq!(
            map.resolve(
                Scope::Approval,
                &KeyEvent::new_with_kind(
                    KeyCode::Char('y'),
                    KeyModifiers::NONE,
                    KeyEventKind::Release
                )
            ),
            None
        );
        assert!(Chord::parse("ctrl-ctrl-a", Platform::Other).is_err());
        assert!(Chord::parse("g g", Platform::Other).is_err());
        assert!(Chord::parse("ctrl-minus", Platform::Other).is_ok());
    }
}
