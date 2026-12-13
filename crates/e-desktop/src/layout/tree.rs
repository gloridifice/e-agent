use std::collections::HashSet;

use super::{Dock, Edge, Id, Key, Node, Zone};

impl Dock {
    pub(super) fn new(id: Id, tabs: Vec<Key>) -> Self {
        Self {
            id,
            active: tabs[0],
            tabs,
            folded: None,
        }
    }

    pub(super) fn remove_tab(&mut self, key: Key) -> usize {
        let index = self.tabs.iter().position(|&k| k == key).unwrap();
        self.tabs.remove(index);
        if self.active == key {
            self.active = self.tabs[index.min(self.tabs.len() - 1)];
        }
        index
    }
}

impl Node {
    fn id(&self) -> Id {
        match self {
            Self::Dock(d) => d.id,
            Self::Split { id, .. } => *id,
        }
    }

    pub(super) fn has_id(&self, id: Id) -> bool {
        self.id() == id
            || matches!(self, Self::Split { children, .. } if children.iter().any(|n| n.has_id(id)))
    }

    pub(super) fn valid(&self, ids: &mut HashSet<Id>, tabs: &mut HashSet<Key>) -> bool {
        if self.id() == 0 || !ids.insert(self.id()) {
            return false;
        }
        match self {
            Self::Dock(d) => d.tabs.contains(&d.active) && d.tabs.iter().all(|&k| tabs.insert(k)),
            Self::Split {
                ratio, children, ..
            } => *ratio > 0.0 && *ratio < 1.0 && children.iter().all(|n| n.valid(ids, tabs)),
        }
    }

    pub(super) fn collect<'a>(&'a self, docks: &mut Vec<&'a Dock>) {
        match self {
            Self::Dock(d) => docks.push(d),
            Self::Split { children, .. } => {
                for child in children.iter() {
                    child.collect(docks);
                }
            }
        }
    }

    pub(super) fn find(&self, matches: impl Fn(&Dock) -> bool + Copy) -> Option<&Dock> {
        match self {
            Self::Dock(d) => matches(d).then_some(d),
            Self::Split { children, .. } => children.iter().find_map(|n| n.find(matches)),
        }
    }

    fn leaf_mut(&mut self, id: Id) -> Option<&mut Self> {
        match self {
            Self::Dock(d) if d.id == id => Some(self),
            Self::Dock(_) => None,
            Self::Split { children, .. } => children.iter_mut().find_map(|n| n.leaf_mut(id)),
        }
    }

    pub(super) fn dock_mut(&mut self, id: Id) -> Option<&mut Dock> {
        match self.leaf_mut(id)? {
            Self::Dock(d) => Some(d),
            _ => unreachable!(),
        }
    }

    fn take(&mut self) -> Self {
        std::mem::replace(self, Self::Dock(Dock::default()))
    }

    pub(super) fn remove(&mut self, id: Id) -> Option<Dock> {
        let Self::Split { children, .. } = self else {
            return None;
        };
        for i in 0..2 {
            if let Self::Dock(d) = &mut children[i]
                && d.id == id
            {
                let dock = std::mem::take(d);
                *self = children[1 - i].take();
                return Some(dock);
            }
            if let Some(dock) = children[i].remove(id) {
                return Some(dock);
            }
        }
        None
    }

    pub(super) fn insert(
        &mut self,
        target: Option<Id>,
        id: Id,
        group: Dock,
        zone: Zone,
        fraction: f32,
    ) {
        let node = match target {
            Some(id) => self.leaf_mut(id).unwrap(),
            None => self,
        };
        let mut children = [Self::Dock(group), node.take()];
        let before = matches!(zone, Zone::Left | Zone::Top);
        if !before {
            children.swap(0, 1);
        }
        *node = Self::Split {
            id,
            vertical: matches!(zone, Zone::Left | Zone::Right),
            ratio: if before { fraction } else { 1.0 - fraction },
            children: Box::new(children),
        };
    }

    pub(super) fn folded(&self) -> bool {
        matches!(self, Self::Dock(d) if d.folded.is_some())
    }

    // Only the edge facing away from the sibling is eligible, and no ancestor
    // may have placed another branch between that edge and the workspace.
    pub(super) fn fold_edge(&self, id: Id) -> Option<Edge> {
        let Self::Split {
            vertical, children, ..
        } = self
        else {
            return None;
        };
        let sides = if *vertical {
            [Edge::Left, Edge::Right]
        } else {
            [Edge::Top, Edge::Bottom]
        };
        for i in 0..2 {
            if matches!(&children[i], Self::Dock(d) if d.id == id) {
                return (!children[1 - i].folded()).then_some(sides[i]);
            }
            if let Some(edge) = children[i].fold_edge(id) {
                return (edge != sides[1 - i]).then_some(edge);
            }
        }
        None
    }

    pub(super) fn repair_folds(&mut self) {
        let mut docks = Vec::new();
        self.collect(&mut docks);
        let folded: Vec<_> = docks
            .into_iter()
            .filter(|d| d.folded.is_some())
            .map(|d| (d.id, d.folded))
            .collect();
        for (id, edge) in folded {
            if self.fold_edge(id) != edge {
                self.dock_mut(id).unwrap().folded = None;
            }
        }
    }
}
