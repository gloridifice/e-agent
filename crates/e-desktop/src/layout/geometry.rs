use super::{Dock, DropTarget, Geometry, Grip, Id, Key, Layout, Node, PROJECTS, Rect, Zone};

const GAP: f32 = 8.0;
const HANDLE: f32 = 10.0;
const NARROW: f32 = 660.0;

impl Rect {
    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    fn edge(self, x: f32, y: f32, limit: f32) -> Option<Zone> {
        [
            (Zone::Left, x - self.x),
            (Zone::Right, self.x + self.w - x),
            (Zone::Top, y - self.y),
            (Zone::Bottom, self.y + self.h - y),
        ]
        .into_iter()
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .filter(|(_, distance)| *distance < limit)
        .map(|(zone, _)| zone)
    }

    fn span(self, vertical: bool) -> f32 {
        if vertical { self.w } else { self.h }
    }

    fn slice(self, vertical: bool, start: f32, length: f32) -> Self {
        if vertical {
            Self {
                x: self.x + start,
                w: length,
                ..self
            }
        } else {
            Self {
                y: self.y + start,
                h: length,
                ..self
            }
        }
    }
}

impl Zone {
    pub(super) fn fraction(self, key: Key, destination: Option<&Dock>) -> f32 {
        if matches!(self, Self::Left | Self::Right) {
            if key == PROJECTS {
                return 0.23;
            }
            if destination.is_some_and(|d| d.tabs == [PROJECTS]) {
                return 0.72;
            }
        }
        0.5
    }

    fn hint(self, area: Rect, fraction: f32) -> Rect {
        let mut rect = match self {
            Self::Left => area.slice(true, 0.0, area.w * fraction),
            Self::Right => area.slice(true, area.w * (1.0 - fraction), area.w * fraction),
            Self::Top => area.slice(false, 0.0, area.h * fraction),
            Self::Bottom => area.slice(false, area.h * (1.0 - fraction), area.h * fraction),
            _ => area,
        };
        let inset = 3.0_f32.min(rect.w / 2.0).min(rect.h / 2.0);
        rect.x += inset;
        rect.y += inset;
        rect.w -= inset * 2.0;
        rect.h -= inset * 2.0;
        rect
    }
}

impl Layout {
    fn solo(&self, area: Rect) -> Option<Id> {
        self.maximized.or((area.w < NARROW).then_some(self.focused))
    }

    pub fn geometry(&self, area: Rect) -> Geometry {
        let mut result = Geometry::default();
        if let Some(id) = self.solo(area) {
            result.docks.push((id, area));
        } else {
            self.root.arrange(area, &mut result);
        }
        result
    }

    pub fn target(&self, area: Rect, x: f32, y: f32) -> Option<DropTarget> {
        let key = self.dock(self.focused)?.active;
        if self.solo(area).is_none()
            && x >= area.x - 6.0
            && x <= area.x + area.w + 6.0
            && y >= area.y - 4.0
            && y <= area.y + area.h + 6.0
            && let Some(zone) = area.edge(x, y, 14.0)
        {
            return Some(DropTarget {
                dock: None,
                zone,
                hint: zone.hint(area, zone.fraction(key, None)),
            });
        }
        let (id, rect) = self
            .geometry(area)
            .docks
            .into_iter()
            .find(|(_, rect)| rect.contains(x, y))?;
        let dock = self.dock(id)?;
        if dock.folded.is_some() {
            return None;
        }
        let limit = 110.0_f32.min(rect.w * 0.24).min(rect.h * 0.25);
        let zone = rect.edge(x, y, limit).unwrap_or(Zone::Center);
        Some(DropTarget {
            dock: Some(id),
            zone,
            hint: zone.hint(rect, zone.fraction(key, Some(dock))),
        })
    }

    pub fn resize(&mut self, id: Id, area: Rect, x: f32, y: f32) {
        if self.solo(area).is_none() && x.is_finite() && y.is_finite() {
            self.root.resize(id, area, x, y);
        }
    }
}

impl Node {
    fn minimum(&self, vertical: bool) -> f32 {
        match self {
            Self::Dock(d) if d.folded.is_some() => HANDLE,
            Self::Dock(_) if !vertical => 180.0,
            Self::Dock(d) if d.active == PROJECTS => 208.0,
            Self::Dock(_) => 320.0,
            Self::Split {
                vertical: axis,
                children,
                ..
            } => {
                let a = children[0].minimum(vertical);
                let b = children[1].minimum(vertical);
                if *axis == vertical {
                    a + gap(children) + b
                } else {
                    a.max(b)
                }
            }
        }
    }

    fn arrange(&self, area: Rect, result: &mut Geometry) {
        match self {
            Self::Dock(d) => result.docks.push((d.id, area)),
            Self::Split {
                id,
                vertical,
                ratio,
                children,
            } => {
                let [a, rect, b] = partition(area, *vertical, *ratio, children);
                if rect.span(*vertical) > 0.0 {
                    result.grips.push(Grip {
                        id: *id,
                        rect,
                        vertical: *vertical,
                    });
                }
                children[0].arrange(a, result);
                children[1].arrange(b, result);
            }
        }
    }

    fn resize(&mut self, grip: Id, area: Rect, x: f32, y: f32) -> bool {
        let Self::Split {
            id,
            vertical,
            ratio,
            children,
        } = self
        else {
            return false;
        };
        if *id == grip {
            let available = area.span(*vertical) - GAP;
            if available > 0.0 && gap(children) > 0.0 {
                let pos = if *vertical { x - area.x } else { y - area.y };
                *ratio = ((pos - GAP / 2.0) / available).clamp(0.03, 0.97);
            }
            return true;
        }
        let [a, _, b] = partition(area, *vertical, *ratio, children);
        children[0].resize(grip, a, x, y) || children[1].resize(grip, b, x, y)
    }
}

fn gap(children: &[Node; 2]) -> f32 {
    if children.iter().any(Node::folded) {
        0.0
    } else {
        GAP
    }
}

fn partition(area: Rect, vertical: bool, ratio: f32, children: &[Node; 2]) -> [Rect; 3] {
    let span = area.span(vertical);
    let gap = gap(children).min(span);
    let available = span - gap;
    let [a, b] = children;
    let first = if a.folded() {
        HANDLE
    } else if b.folded() {
        available - HANDLE
    } else {
        let min_a = a.minimum(vertical);
        let min_b = b.minimum(vertical);
        if available < min_a + min_b {
            available * min_a / (min_a + min_b)
        } else {
            (available * ratio).max(min_a).min(available - min_b)
        }
    };
    let first = first.round().clamp(0.0, available);
    [
        area.slice(vertical, 0.0, first),
        area.slice(vertical, first, gap),
        area.slice(vertical, first + gap, available - first),
    ]
}
