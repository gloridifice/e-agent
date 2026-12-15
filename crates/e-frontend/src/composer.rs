/// A recalled draft stays in single-step browsing until the editor takes over.
#[derive(Clone, Copy, Default)]
pub enum HistoryNavigation {
    #[default]
    Editing,
    Armed {
        up: bool,
    },
    Browsing,
}

impl HistoryNavigation {
    pub fn browsing(self) -> bool {
        matches!(self, Self::Browsing)
    }

    /// Called only after visual movement and completion have declined the key.
    pub fn step(&mut self, up: bool, empty: bool, repeat: bool) -> bool {
        if repeat {
            return false;
        }
        if empty || self.browsing() || matches!(*self, Self::Armed { up: prev } if prev == up) {
            *self = Self::Browsing;
            true
        } else {
            *self = Self::Armed { up };
            false
        }
    }
}
