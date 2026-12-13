//! Native MCP sign-in links stay usable while the masked callback editor has focus.

use crate::key_mapping::{Action, KeyMapping, MappedKey, Scope};
use crossterm::event::KeyEvent;

pub(crate) const LINK_ACTIONS: &[Action] = &[Action::OpenLink, Action::CopyLink];

pub(crate) fn input(mapping: &KeyMapping, key: &KeyEvent, focus: Scope) -> MappedKey {
    match mapping.resolve(Scope::Mcp, key) {
        Some(action) if LINK_ACTIONS.contains(&action) => MappedKey::Command(action),
        _ => mapping.input(focus, key),
    }
}
