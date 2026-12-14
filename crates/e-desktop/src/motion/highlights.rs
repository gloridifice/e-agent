use super::{Rect, SlidingFill, Transition};
use std::{cell::Cell, rc::Rc};
use yummy_gpui::kit::*;

/// One retained pair per group. Only the hovered and selected items report bounds.
pub(crate) struct SlidingHighlights<K: Copy> {
    state: Rc<State<K>>,
    selected: Option<K>,
    outset_y: Pixels,
}

#[derive(Default)]
struct State<K: Copy> {
    hovered: Cell<Option<K>>,
    hover: Track<K>,
    selection: Track<K>,
}

impl<K: Copy + Eq + Default + 'static> SlidingHighlights<K> {
    pub fn new(id: impl Into<ElementId>, selected: Option<K>, w: &mut Window) -> Self {
        let state = w.with_global_id(id.into(), |id, w| {
            w.with_element_state(id, |state: Option<Rc<State<K>>>, _| {
                let state = state.unwrap_or_default();
                (state.clone(), state)
            })
        });
        Self {
            state,
            selected,
            outset_y: px(0.),
        }
    }

    /// Extend both fills vertically without changing the measured targets.
    pub fn outset_y(mut self, amount: Pixels) -> Self {
        self.outset_y = amount;
        self
    }

    pub fn hovered(&self) -> Option<K> {
        self.state.hovered.get()
    }

    pub fn item(&self, key: K, row: Stateful<Div>) -> Stateful<Div> {
        let state = self.state.clone();
        let hovered = self.hovered() == Some(key);
        let selected = self.selected == Some(key);
        let row = row
            .relative()
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(move |over, w, _| {
                if *over || state.hovered.get() == Some(key) {
                    state.hovered.set(over.then_some(key));
                    w.refresh();
                }
            });
        if !hovered && !selected {
            return row;
        }
        let state = self.state.clone();
        row.child(
            canvas(
                move |bounds, _, _| {
                    if hovered {
                        state.hover.bounds.set(Some(bounds));
                    }
                    if selected {
                        state.selection.bounds.set(Some(bounds));
                    }
                },
                |_, _, _, _| (),
            )
            .absolute()
            .inset_0(),
        )
    }

    pub fn layer(&self, hover: Rgba, selection: Rgba, radius: Pixels) -> impl IntoElement + use<K> {
        self.paint(hover, selection, radius, None, true)
    }

    pub fn paint(
        &self,
        hover: Rgba,
        selection: Rgba,
        radius: Pixels,
        scroll: Option<ScrollHandle>,
        animate_selection: bool,
    ) -> impl IntoElement + use<K> {
        let state = self.state.clone();
        let selected = self.selected;
        let outset_y = self.outset_y;
        canvas(
            |_, _, _| (),
            move |bounds, _, w, cx| {
                let origin = scroll
                    .as_ref()
                    .map_or(bounds.origin, |s| s.bounds().origin + s.offset());
                let mask = scroll.as_ref().map(|s| ContentMask { bounds: s.bounds() });
                let animate = !cx.reduce_motion();
                w.with_content_mask(mask, |w| {
                    for (track, key, color, focus) in [
                        (&state.hover, state.hovered.get(), hover, false),
                        (&state.selection, selected, selection, true),
                    ] {
                        let goal = track.bounds.take().map(|b| Rect {
                            x: (b.left() - origin.x).into(),
                            y: (b.top() - origin.y).into(),
                            w: b.size.width.into(),
                            h: b.size.height.into(),
                        });
                        let animate = animate && (!focus || animate_selection);
                        if let Some((rect, alpha)) = track.sample(key, goal, focus, animate, w) {
                            let area = Bounds::new(
                                origin + point(px(rect.x), px(rect.y) - outset_y),
                                size(px(rect.w), px(rect.h) + outset_y * 2.),
                            );
                            w.paint_quad(
                                fill(
                                    area,
                                    Rgba {
                                        a: color.a * alpha,
                                        ..color
                                    },
                                )
                                .corner_radii(radius),
                            );
                        }
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    }
}

#[derive(Default)]
struct Track<K> {
    bounds: Cell<Option<Bounds<Pixels>>>,
    motion: Cell<Option<Motion<K>>>,
}

struct Motion<K> {
    key: Option<K>,
    goal: Option<Rect>,
    position: SlidingFill,
    rect: Rect,
    opacity: Transition<f32>,
}

impl<K: Copy + Eq> Track<K> {
    fn sample(
        &self,
        key: Option<K>,
        goal: Option<Rect>,
        selected: bool,
        animate: bool,
        w: &mut Window,
    ) -> Option<(Rect, f32)> {
        let previous = self.motion.take();
        // Virtualized selections must not leave a highlight on a recycled row.
        if selected && key.is_some() && goal.is_none() {
            return None;
        }
        let mut motion = match previous {
            Some(motion) => motion,
            None => {
                let rect = goal?;
                Motion {
                    key,
                    goal,
                    position: SlidingFill::new(rect),
                    rect,
                    opacity: Transition::new(f32::from(selected)),
                }
            }
        };
        let alpha = motion
            .opacity
            .sample(f32::from(goal.is_some()), 150., animate, w);
        let reflow = motion.key == key && motion.goal != goal;
        motion.rect = motion.position.sample(
            goal.unwrap_or(motion.rect),
            animate && !reflow && alpha > 0. && goal.is_some(),
            w,
        );
        motion.key = key;
        motion.goal = goal;
        let rect = motion.rect;
        if alpha > 0. || goal.is_some() {
            self.motion.set(Some(motion));
        }
        (alpha > 0.).then_some((rect, alpha))
    }
}
