use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::port::Key;

mod geometry;
#[cfg(test)]
mod tests;
mod tree;

pub type Id = u64;
const PROJECTS: Key = 0;
const DEFAULT_RATIO: f32 = 0.186;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Dock {
    pub id: Id,
    pub tabs: Vec<Key>,
    pub active: Key,
    pub folded: Option<Edge>,
}

#[derive(Debug, Clone, Copy)]
pub struct Grip {
    pub id: Id,
    pub rect: Rect,
    pub vertical: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Geometry {
    pub docks: Vec<(Id, Rect)>,
    pub grips: Vec<Grip>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Center,
    Insert(usize),
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy)]
pub struct DropTarget {
    pub dock: Option<Id>,
    pub zone: Zone,
    pub hint: Rect,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum Node {
    Dock(Dock),
    Split {
        id: Id,
        vertical: bool,
        ratio: f32,
        children: Box<[Node; 2]>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Layout {
    root: Node,
    focused: Id,
    maximized: Option<Id>,
    #[serde(skip)]
    last_id: Id,
}

impl Layout {
    pub fn new(mut tabs: Vec<Key>) -> Self {
        let mut layout = Self {
            root: Node::Dock(Dock::new(1, vec![PROJECTS])),
            focused: 1,
            maximized: None,
            last_id: 1,
        };
        let mut seen = HashSet::from([PROJECTS]);
        tabs.retain(|key| seen.insert(*key));
        if !tabs.is_empty() {
            layout.add_sessions(tabs);
        }
        layout
    }

    pub fn valid(&self) -> bool {
        let mut tabs = HashSet::new();
        self.root.valid(&mut HashSet::new(), &mut tabs)
            && tabs.contains(&PROJECTS)
            && self.dock(self.focused).is_some_and(|d| d.folded.is_none())
            && self.maximized.is_none_or(|id| id == self.focused)
            && self
                .docks()
                .iter()
                .all(|d| d.folded.is_none() || d.folded == self.root.fold_edge(d.id))
    }

    pub fn docks(&self) -> Vec<&Dock> {
        let mut docks = Vec::new();
        self.root.collect(&mut docks);
        docks
    }

    pub fn dock(&self, id: Id) -> Option<&Dock> {
        self.root.find(|d| d.id == id)
    }

    pub fn focused(&self) -> Id {
        self.focused
    }

    pub fn single_column_beside_projects(&self) -> bool {
        fn stacked(node: &Node, sidebar: &mut bool) -> bool {
            let Node::Split {
                vertical, children, ..
            } = node
            else {
                return true;
            };
            if *vertical {
                if !matches!(&children[0], Node::Dock(d) if d.active == PROJECTS && d.folded.is_none())
                {
                    return false;
                }
                *sidebar = true;
            }
            children.iter().all(|child| stacked(child, sidebar))
        }

        let mut sidebar = false;
        self.maximized.is_none() && stacked(&self.root, &mut sidebar) && sidebar
    }

    pub fn maximized(&self) -> Option<Id> {
        self.maximized
    }

    pub fn focus(&mut self, id: Id) {
        if let Some(dock) = self.root.dock_mut(id) {
            dock.folded = None;
            self.focused = id;
            if self.maximized != Some(id) {
                self.maximized = None;
            }
        }
    }

    pub fn toggle_max(&mut self, id: Id) {
        if self.dock(id).is_some() {
            self.focus(id);
            self.maximized = (self.maximized != Some(id)).then_some(id);
        }
    }

    pub fn toggle_fold(&mut self, id: Id) {
        if self.maximized.is_some() {
            return;
        }
        if self.dock(id).is_some_and(|d| d.folded.is_some()) {
            self.focus(id);
        } else if let Some(edge) = self.root.fold_edge(id) {
            self.root.dock_mut(id).unwrap().folded = Some(edge);
            self.repair_focus();
        }
    }

    pub fn open(&mut self, key: Key, preferred: Option<Id>) {
        let existing = self.root.find(|d| d.tabs.contains(&key));
        let destination = existing
            .or_else(|| preferred.and_then(|id| self.dock(id)))
            .or_else(|| self.dock(self.focused).filter(|d| d.active != PROJECTS))
            .or_else(|| self.root.find(|d| d.active != PROJECTS))
            .or_else(|| self.root.find(|d| d.tabs.len() > 1));
        if let Some(dock) = destination {
            let id = dock.id;
            let append = existing.is_none();
            let dock = self.root.dock_mut(id).unwrap();
            if append {
                dock.tabs.push(key);
            }
            dock.active = key;
            self.focus(id);
        } else {
            self.add_sessions(vec![key]);
        }
    }

    pub fn open_terminal(&mut self, key: Key, area: Rect, is_terminal: impl Fn(Key) -> bool) {
        let destination = self
            .docks()
            .into_iter()
            .filter(|d| d.tabs.iter().copied().any(&is_terminal))
            .max_by_key(|d| {
                (
                    d.id == self.focused,
                    d.folded.is_none(),
                    is_terminal(d.active),
                )
            })
            .map(|d| d.id);
        if let Some(id) = destination {
            self.open(key, Some(id));
            return;
        }
        let wide = self
            .geometry(area)
            .docks
            .iter()
            .any(|(id, rect)| *id == self.focused && rect.w >= 1000.);
        let (edge, fraction) = if wide {
            (Zone::Right, 0.45)
        } else {
            (Zone::Bottom, 0.35)
        };
        let id = self.allocate();
        let split = self.allocate();
        self.root.insert(
            Some(self.focused),
            split,
            Dock::new(id, vec![key]),
            edge,
            fraction,
        );
        self.focus(id);
        self.root.repair_folds();
    }

    pub fn replace_tab(&mut self, old: Key, new: Key) {
        let id = self.root.find(|d| d.tabs.contains(&old)).unwrap().id;
        let dock = self.root.dock_mut(id).unwrap();
        let slot = dock.tabs.iter_mut().find(|k| **k == old).unwrap();
        *slot = new;
        dock.active = new;
    }

    pub fn close(&mut self, key: Key) {
        if key == PROJECTS {
            return;
        }
        if let Some(dock) = self.root.find(|d| d.tabs.contains(&key)) {
            let id = dock.id;
            if dock.tabs.len() == 1 {
                self.root.remove(id);
                self.root.repair_folds();
                self.repair_focus();
            } else {
                self.root.dock_mut(id).unwrap().remove_tab(key);
            }
        }
    }

    pub fn move_tabs(&mut self, from: Id, tab: Option<Key>, target: DropTarget) {
        let Some(source) = self.dock(from) else {
            return;
        };
        let entire = tab.is_none() || source.tabs.len() == 1;
        let merge = matches!(target.zone, Zone::Center | Zone::Insert(_));
        if tab.is_some_and(|key| !source.tabs.contains(&key))
            || target.dock.is_some_and(|id| self.dock(id).is_none())
            || (merge && target.dock.is_none())
            || (entire && (target.dock == Some(from) || matches!(self.root, Node::Dock(_))))
        {
            return;
        }

        let split = (!merge).then(|| self.allocate());
        let mut index = match target.zone {
            Zone::Insert(i) => i,
            _ => usize::MAX,
        };
        let group = if entire {
            self.root.remove(from).unwrap()
        } else {
            let key = tab.unwrap();
            let old = self.root.dock_mut(from).unwrap().remove_tab(key);
            if target.dock == Some(from) && old < index {
                index -= 1;
            }
            Dock::new(if merge { from } else { self.allocate() }, vec![key])
        };
        let focus = if let Some(split) = split {
            let id = group.id;
            let fraction = target
                .zone
                .fraction(group.active, target.dock.and_then(|id| self.dock(id)));
            self.root
                .insert(target.dock, split, group, target.zone, fraction);
            id
        } else {
            let destination = self.root.dock_mut(target.dock.unwrap()).unwrap();
            let index = index.min(destination.tabs.len());
            destination.tabs.splice(index..index, group.tabs);
            destination.active = group.active;
            destination.id
        };
        self.maximized = None;
        self.focus(focus);
        self.root.repair_folds();
    }

    fn allocate(&mut self) -> Id {
        loop {
            self.last_id = self.last_id.wrapping_add(1).max(1);
            if !self.root.has_id(self.last_id) {
                return self.last_id;
            }
        }
    }

    fn add_sessions(&mut self, tabs: Vec<Key>) {
        let id = self.allocate();
        let split = self.allocate();
        self.root.insert(
            None,
            split,
            Dock::new(id, tabs),
            Zone::Right,
            1.0 - DEFAULT_RATIO,
        );
        self.focus(id);
        self.root.repair_folds();
    }

    fn repair_focus(&mut self) {
        if self.dock(self.focused).is_some_and(|d| d.folded.is_none()) {
            return;
        }
        let dock = self
            .root
            .find(|d| d.folded.is_none() && d.active != PROJECTS)
            .or_else(|| self.root.find(|d| d.folded.is_none()))
            .unwrap();
        self.focus(dock.id);
    }
}
