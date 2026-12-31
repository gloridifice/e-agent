use super::dictation::VoicePreview;
use super::*;
use crate::{
    content,
    desktop::{Chat, PanelTab, Takeover},
};
use crate::{i18n::tr, port::DecisionReview};
pub(super) use e_native_ui::components::action::{TOOL_HEIGHT, composer_button};
use e_native_ui::components::{
    action::{TOOL_INSET, Variant, icon_button, sized_button},
    input::hinted_textarea,
    surface::ControlSize,
};
use yummy_gpui::kit::base::{ElementExt, TextSelection, TextSelectionScopeId};

pub(super) fn selection_pane(
    view: Div,
    pane: TextSelectionScopeId,
    owner: Option<TextSelectionScopeId>,
    cx: &Cx,
) -> impl IntoElement + use<> {
    // The component root restores the default scope every frame. Keep the
    // origin there and exclude the other panes until the gesture is sealed.
    let scope = if owner.is_some_and(|id| id != pane) {
        pane
    } else {
        TextSelectionScopeId::default()
    };
    let begin = cx.listener(move |s, e: &MouseDownEvent, w, cx| {
        if s.attachment_peek.covers_other_pane(pane, e.position)
            || s.citations.overlay_at(e.position)
        {
            return;
        }
        if e.modifiers.shift && s.selection_owner != Some(pane) {
            TextSelection::clear(w, cx);
        }
        if !TextSelection::is_selectable_at(e.position, w, cx) {
            yummy_gpui::kit::base::GlobalState::suppress_text_selection(cx);
            return;
        }
        s.selection_owner = Some(pane);
        s.selecting_text = true;
        cx.notify();
    });
    // Preview's scroll body occludes the parent hitbox, so use the painted pane bounds.
    view.relative()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, w, _| {
                    w.on_mouse_event(move |e: &MouseDownEvent, phase, w, cx| {
                        if phase.capture()
                            && e.button == MouseButton::Left
                            && bounds.contains(&e.position)
                        {
                            begin(e, w, cx);
                        }
                    });
                },
            )
            .absolute()
            .inset_0(),
        )
        .text_selection_scope(scope)
}

mod pane;
mod panels;
pub(crate) mod questions;
pub(super) mod queue;
mod scrollbar;
pub(super) use scrollbar::ThumbDrag;
pub(super) fn preview_title() -> &'static str {
    tr("工具预览", "Tool Preview")
}

pub(super) fn status_title() -> &'static str {
    tr("状态", "Status")
}

impl Desktop {
    fn focus_preview(&mut self, k: Key, w: &mut Window, cx: &mut Cx) {
        self.preview_focus = Some(k);
        w.focus(&self.focus, cx);
    }

    pub(super) fn finish_selection(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.selecting_text {
            TextSelection::end(w, cx);
            self.selecting_text = false;
            cx.notify();
        }
    }

    pub(super) fn conversation(
        &mut self,
        k: Key,
        rect: Rect,
        shift: f32,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Div {
        let owner = self.selection_owner.filter(|_| self.selecting_text);
        let bot = self.bot_frame(k, cx);
        let c = self.chats.get_mut(&k).unwrap();
        c.transcript.citation_replies.begin();
        zone!("Conversation.Render");
        plot!("Desktop.TotalItems", c.transcript.items.len());
        let collapsed = c.panels_collapsed();
        let full = c.panels.full || (!collapsed && rect.w < CHAT_MIN + PREVIEW_MIN);
        let target = if full {
            rect.w
        } else if collapsed {
            0.
        } else {
            c.panels
                .preferred_width(c.preview.prefs, rect.w)
                .clamp(PREVIEW_MIN, rect.w - CHAT_MIN)
        };
        let animate_width = c.panels.active == PanelTab::Preview
            && !c.motion.history_pending
            && self.drag.is_none()
            && !cx.reduce_motion();
        let width = c
            .motion
            .width
            .get_or_insert_with(|| Transition::new(target))
            .sample(target, 190., animate_width, w)
            .min(rect.w);
        if full || cx.reduce_motion() || self.drag.is_some() {
            c.motion.flight = None;
            c.motion.callbacks.cancel();
        }
        let mut body = div().flex().flex_1().min_h_0().relative().overflow_hidden();
        let status_panel = if c.panels.active == PanelTab::Status
            && width > 1.
            && let Some(bot) = bot.as_ref()
            && let Some(status) = &mut c.panels.status
        {
            status.files.refresh(
                k,
                &c.session.info.cwd,
                &c.transcript.items,
                &c.transcript.index,
                cx,
            );
            Some(w.with_element_namespace(("bot-status", k), |w| {
                bot.status_panel(k, c, width, &self.branches, w, cx)
            }))
        } else {
            None
        };
        if rect.w - width > 1. {
            // GPUI consumes this request once, against the new layout's scroll range.
            if c.viewport.at_end() {
                if c.viewport.list.is_none() && !c.viewport.manual_scroll {
                    c.viewport.scroll.scroll_to_bottom();
                }
                if c.session.status == Status::Unread && w.is_window_active() {
                    c.session.status = Status::Idle;
                    w.request_animation_frame();
                }
            }
            c.viewport.manual_scroll |= self.drag.is_some();
            let chat_width = rect.w - width;
            let deck = Deck {
                bot,
                width: chat_width.min(CHAT_MAX) - 2. * chat_inset(chat_width),
                style: self.attachment_style,
                images: self.card_images.clone(),
            };
            let frame = transcript_frame(
                k,
                c,
                deck.bot.is_some(),
                self.show_activity_icons,
                self.message_clock.clone(),
                w,
                cx,
            );
            let held = matches!(&self.drag, Some(Drag::Thumb(d)) if d.key == k);
            let composer = ComposerFrame {
                hint: self.composer_hints[usize::from(c.follow_up())].clone(),
                actions: if c.remote.is_none() {
                    self.actions.buttons(&c.session.info.cwd)
                } else {
                    Vec::new()
                },
                voice: self.voice.preview(k),
                active: self.composer_activity.is_active(k),
            };
            // Preview consumes part of the dock's gutter, not the column's inner width.
            let offset = if chat_width > CHAT_MAX {
                let gutter = (chat_width - CHAT_MAX) * 0.5;
                let progress = (shift / ((rect.w - CHAT_MAX) * 0.5)).min(1.);
                -gutter * progress
            } else {
                0.
            };
            let pane = ChatPane {
                width: chat_width,
                height: rect.h,
                offset: px(offset),
            };
            let transcript = chat(frame, c, pane, deck, composer, w, cx);
            let bar = scrollbar::overlay(k, c, held, w, cx);
            let ty = typography::current(cx);
            let pane = div()
                .relative()
                .flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(pane::pane(ty.rem(ty.conversation), transcript))
                .child(bar);
            body = body.child(selection_pane(
                pane.key_context("Transcript"),
                c.viewport.transcript_scope,
                owner,
                cx,
            ));
        }
        if width > 1. {
            let contents = match c.panels.active {
                PanelTab::Status => status_panel.unwrap_or_else(div).into_any_element(),
                PanelTab::Preview => {
                    let preview = detail(k, c, full, self.mask_sensitive_previews, w, cx)
                        .key_context("Preview")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, _, w, cx| s.focus_preview(k, w, cx)),
                        );
                    let ty = typography::current(cx);
                    let preview = selection_pane(preview, c.preview.preview_scope, owner, cx);
                    pane::pane(ty.rem(ty.preview), preview).into_any_element()
                }
                PanelTab::Instance(key) => {
                    Self::terminal_body(key, &self.panels[&key], cx).into_any_element()
                }
            };
            body = body.child(
                column()
                    .w(px(width))
                    .h_full()
                    .flex_shrink_0()
                    .overflow_hidden()
                    .when(!full, |panel| panel.pl(px(10_f32.min(width))))
                    .child(contents)
                    .child(panels::strip(k, c, &self.panels, width, full, w, cx)),
            );
        }
        if !full {
            let held = matches!(self.drag, Some(Drag::Detail { key, .. }) if key == k);
            let hit = div()
                .absolute()
                .top_0()
                .bottom_0()
                .right(px((width - 6.).max(0.)))
                .w(px(12.));
            let handle = effects::Handle::new(("detail-grip", k), hit, held, w, cx)
                .bar(true)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                        let c = &s.chats[&k];
                        s.drag = Some(Drag::Detail {
                            key: k,
                            rect,
                            start: e.position.x,
                            start_width: width,
                            moved: false,
                            original: c.preview.prefs,
                            auto: c.panels.auto_hidden,
                            show_empty: c.panels.show_empty,
                        });
                        cx.stop_propagation();
                        cx.notify();
                    }),
                );
            body = body.child(handle);
        }
        if let Some((nonce, review)) = &c.session.decision
            && let DecisionReview::Standard(message) = review
            && c.session.controller
            && c.session.connected
        {
            body = body.child(approval_overlay(k, *nonce, message, c, rect, w, cx));
        }
        if std::mem::take(&mut c.viewport.scrolling_up) && c.session.connected && c.transcript.older
        {
            let near_top = if let Some(list) = &c.viewport.list {
                let top = list.logical_scroll_top();
                let height = list.viewport_bounds().size.height;
                (top.item_ix <= 3 && top.offset_in_item <= height)
                    || list.max_offset_for_scrollbar().y <= px(0.)
            } else {
                -c.viewport.scroll.offset().y <= c.viewport.scroll.bounds().size.height
            };
            if near_top {
                self.dispatch(Command::Older(k));
            }
        }
        #[cfg(feature = "tracy")]
        crate::profile::switch::built(k);
        body
    }
}

fn return_button(k: Key, c: &mut Chat, w: &mut Window, cx: &mut Cx) -> Option<Div> {
    let gap = c.viewport.bottom_gap();
    let returning = c.motion.return_to_bottom.is_some();
    if let Some(motion) = &mut c.motion.return_to_bottom {
        let remaining = motion.sample(0., 240., !cx.reduce_motion(), w).min(gap);
        if remaining <= 0. {
            c.motion.return_to_bottom = None;
            c.show_scrollbar(k, cx);
            w.request_animation_frame();
            if let Some(list) = &c.viewport.list {
                list.set_follow_mode(FollowMode::Tail);
            } else {
                c.viewport.scroll.scroll_to_bottom();
            }
        } else if let Some(list) = &c.viewport.list {
            list.scroll_by(px(gap - remaining));
        } else {
            let mut offset = c.viewport.scroll.offset();
            offset.y -= px(gap - remaining);
            c.viewport.scroll.set_offset(offset);
        }
    }
    let visible = !returning && gap > 24.;
    let opacity = effects::fade(("return-fade", k), visible, 120., w, cx);
    if opacity <= 0. {
        return None;
    }
    let colors = crate::theme::colors(cx);
    let (button, over) = interactive(("return-bottom", k), w, cx);
    Some(
        row()
            .absolute()
            .bottom(px(16.))
            .w_full()
            .justify_center()
            .child(
                button
                    .size(px(32.))
                    .rounded_full()
                    .shadow_sm()
                    .justify_center()
                    .cursor_pointer()
                    .opacity(opacity)
                    .bg(mix(colors.panel, colors.hover, over))
                    .text_color(rgb(colors.text))
                    .child(glyph(Glyph::ArrowDown, 18.))
                    .on_click(click(cx, move |s, _, cx| {
                        let c = s.chats.get_mut(&k).unwrap();
                        c.show_scrollbar(k, cx);
                        c.viewport.deferred_wheel = px(0.);
                        c.motion.return_to_bottom = Some(Transition::new(c.viewport.bottom_gap()));
                        cx.notify();
                    })),
            ),
    )
}

fn transcript_frame(
    k: Key,
    c: &mut Chat,
    bot: bool,
    show_activity_icons: bool,
    clock: content::AnimationClock,
    w: &mut Window,
    cx: &mut Cx,
) -> content::TranscriptFrame {
    let animate = !std::mem::take(&mut c.viewport.manual_scroll)
        && !c.motion.history_pending
        && !cx.reduce_motion();
    let history = std::mem::take(&mut c.motion.history_pending);
    let previous = std::mem::replace(
        &mut c.motion.previous_token,
        c.transcript.index.next_token(),
    );
    let reveal = content::Reveal::new(k, c, history, previous, w, cx);
    let flight = content::SendFlight::frame(&mut c.motion.flight, w);
    let read_time = bot
        .then(|| {
            let read = c.motion.read_time.as_ref();
            let live = read.and_then(|r| Some((r.token, r.label.clone()?)));
            let ((token, label), opacity, _) =
                effects::presence(("bot-read-time", k), live, 120., w, cx)?;
            read.is_none_or(|r| r.token == token)
                .then_some((token, label, opacity))
        })
        .flatten();
    // GPUI holds the list's mutable borrow while rendering rows.
    content::TranscriptFrame {
        pending_layout: Default::default(),
        read_time,
        callbacks: c.motion.callbacks.frame(animate && c.viewport.at_end(), w),
        clock,
        reveal,
        flight,
        animate,
        show_activity_icons,
        responding: !bot && c.show_responding(),
    }
}

struct ChatPane {
    width: f32,
    height: f32,
    offset: Pixels,
}

fn chat(
    transcript: content::TranscriptFrame,
    c: &mut Chat,
    pane: ChatPane,
    deck: Deck,
    composer: ComposerFrame,
    w: &mut Window,
    cx: &mut Cx,
) -> impl IntoElement + use<> {
    let k = transcript.reveal.key;
    c.viewport.restored_top = None;
    let button = return_button(k, c, w, cx).map(|bar| bar.left(pane.offset));
    let pending = transcript.pending_layout.clone();
    let waiting = move |first: usize, top: ListOffset| {
        pending
            .borrow()
            .iter()
            .any(|(&i, layout)| (first..=top.item_ix).contains(&i) && !layout.ready())
    };
    let before = c.viewport.list.as_ref().map(ListState::logical_scroll_top);
    let burst = std::cell::Cell::new(px(0.));
    if c.viewport.deferred_wheel != px(0.) {
        let waiting = waiting.clone();
        cx.defer_in(w, move |s, _, cx| {
            let Some(chat) = s.chats.get_mut(&k) else {
                return;
            };
            let viewport = &mut chat.viewport;
            let Some(list) = &viewport.list else { return };
            if list.viewport_bounds().size.height > px(0.)
                && (viewport.deferred_wheel < px(0.) || !waiting(0, list.logical_scroll_top()))
            {
                viewport.replay_wheel();
                cx.notify();
            }
        });
    }
    let (head, head_inset) = deck
        .bot
        .as_ref()
        .filter(|_| c.session.decision.is_none() && pane.height >= 400.)
        .map(|bot| bot::head(k, bot, pane.width, w, cx))
        .unzip();
    // Beside an open panel even short bubbles can run under the centered controls.
    let clearance = if c.panels_collapsed() {
        px(0.)
    } else {
        head_inset.unwrap_or_default()
    };
    let first_padding = head_inset.map_or(px(9.), |inset| inset - clearance);
    let frame = ChatFrame {
        composer,
        k,
        width: pane.width,
        height: pane.height,
        offset: pane.offset,
        first_padding,
        deck,
        transcript,
        visible_heights: Default::default(),
        reading_history: c.viewport.list.is_some() && !c.viewport.at_end(),
        top: c
            .viewport
            .list
            .as_ref()
            .map(|list| list.viewport_bounds().top()),
    };
    let container = column()
        .id(("chat", k))
        .relative()
        .overflow_hidden()
        .child(frame.transcript.reveal.activity_layer(cx))
        .text_size(type_size(13.))
        .flex_1()
        .min_h_0()
        .w_full()
        .items_center()
        .on_scroll(cx.listener(move |s, event: &ScrollEvent, _, cx| {
            let c = s.chats.get_mut(&k).unwrap();
            c.show_scrollbar(k, cx);
            let dy = event.delta.pixel_delta(px(20.)).y;
            if let Some(list) = &c.viewport.list
                && let Some(top) = c.viewport.restored_top.or(before)
            {
                let distance = burst.get() + dy;
                burst.set(distance);
                if c.viewport.restored_top.is_some()
                    || c.viewport.deferred_wheel != px(0.)
                    || distance > list.viewport_bounds().size.height * 0.9
                    || (distance > px(0.) && waiting(list.logical_scroll_top().item_ix, top))
                {
                    c.viewport.hold_wheel(top, burst.take());
                }
            }
            c.viewport.scrolling_up = dy > px(0.);
            c.viewport.manual_scroll = true;
            c.motion.return_to_bottom = None;
            c.motion.flight = None;
            c.motion.callbacks.cancel();
            cx.notify();
        }));
    let inset = f32::from(content::activity_text_inset(cx));
    let gallery_width = (frame.deck.width - inset).max(1.);
    if c.gallery.width != gallery_width {
        // Capture the reading fraction before GPUI drops its size hints on resize.
        if let Some(list) = &c.viewport.list
            && let Some(top) = before
            && top.offset_in_item > px(0.)
            && list
                .bounds_for_item(top.item_ix)
                .is_some_and(|b| b.size.height > list.viewport_bounds().size.height)
        {
            list.remeasure();
        }
        c.gallery.width = gallery_width;
        c.gallery.heights.clear();
        c.gallery.dirty = true;
    }
    let viewport = if let Some(state) = c.viewport.list.clone() {
        let pending = frame.transcript.pending_layout.clone();
        state.set_item_measurement_readiness(move |index, _| {
            pending
                .borrow()
                .get(&index)
                .is_none_or(|layout| layout.ready())
        });
        let view = cx.weak_entity();
        let top = state.logical_scroll_top();
        let known = state.bounds_for_item(top.item_ix).map(|b| b.size);
        let frame = std::rc::Rc::new(frame);
        let measure = frame.clone();
        let monitor = view.clone();
        container
            .child(
                list(state, move |index, w, cx| {
                    view.update(cx, |s, cx| {
                        let Some(chat) = s.chats.get(&k) else {
                            return div().into_any_element();
                        };
                        let capture_height = chat.gallery.active()
                            && index < chat.transcript.rows.len()
                            && !chat.gallery.heights.contains_key(&index);
                        w.with_element_namespace(("chat-row", k), |w| {
                            let owner =
                                chat.transcript.rows.get(index).map_or(usize::MAX, |r| {
                                    chat.transcript.index.token(r.items.start)
                                });
                            let kind = if chat
                                .transcript
                                .rows
                                .get(index)
                                .is_some_and(|row| row.fold.is_some())
                            {
                                "fold"
                            } else {
                                "item"
                            };
                            w.with_element_namespace((kind, owner), |w| {
                                let row = column()
                                    .w_full()
                                    .items_center()
                                    .child(frame.render(chat, Some(index), w, cx))
                                    .when(capture_height, |row| {
                                        let frame = frame.clone();
                                        row.on_prepaint(move |bounds, _, _| {
                                            frame
                                                .visible_heights
                                                .borrow_mut()
                                                .push((index, f32::from(bounds.size.height)));
                                        })
                                    });
                                if index == top.item_ix
                                    && let Some(layout) =
                                        frame.transcript.pending_layout.borrow().get(&index)
                                {
                                    return layout.guard(row, known, frame.width, w);
                                }
                                row.into_any_element()
                            })
                        })
                    })
                    .unwrap_or_else(|_| div().into_any_element())
                })
                .size_full(),
            )
            .when(c.gallery.active(), |container| {
                container.child(
                    canvas(
                        move |bounds, w, cx| {
                            let _ = monitor.update(cx, |s, cx| {
                                if let Some(chat) = s.chats.get_mut(&k) {
                                    measure.trim_images(chat, bounds.size, w, cx);
                                }
                            });
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
            })
    } else {
        container
            .overflow_y_scroll()
            .track_scroll(&c.viewport.scroll)
            .child(w.with_element_namespace(("chat-row", k), |w| frame.render(c, None, w, cx)))
    };
    let edge = ScrollEdge::transcript(cx).leading_space(first_padding);
    let edge = match &c.viewport.list {
        Some(list) => edge.virtual_list(list),
        None => edge.tracked(&c.viewport.scroll),
    };
    let conversation = column()
        .id(("conversation", k))
        .relative()
        .size_full()
        .min_h_0()
        .items_center()
        .on_drop(cx.listener(move |s, paths: &ExternalPaths, w, cx| {
            cx.stop_propagation();
            if s.viewer.is_none() && s.menu.is_none() {
                s.import_paths(k, paths.paths().to_vec(), w, cx);
            }
        }))
        .children(workspace_trust(k, c, w, cx).map(|bar| bar.relative().left(pane.offset)));
    match head {
        Some(head) => conversation.child(
            column()
                .relative()
                .pt(clearance)
                .flex_1()
                .min_h_0()
                .w_full()
                .items_center()
                .overflow_hidden()
                .child(viewport)
                .child(edge)
                .child(
                    column()
                        .absolute()
                        .top_0()
                        .left(pane.offset)
                        .w_full()
                        .items_center()
                        .child(head),
                ),
        ),
        None => conversation.child(viewport).child(edge),
    }
    .children(button)
}

fn approval_overlay(
    k: Key,
    nonce: u64,
    message: &crate::port::ReviewText,
    chat: &Chat,
    rect: Rect,
    w: &mut Window,
    cx: &Cx,
) -> Div {
    use e_native_ui::components::action::{Variant, button_with};
    use e_runtime::{ApprovalAction, ApprovalScope};

    let colors = crate::theme::colors(cx);
    let scale = (f32::from(w.rem_size()) / 16.).max(1.);
    let readable = rect.w >= 76. + 240. * scale && rect.h >= 150. + 160. * scale;
    let mut actions = row().gap(px(10.)).justify_end().flex_wrap().flex_shrink_0();
    let side_actions = !readable && rect.w >= 400. * scale;
    if !readable {
        actions = actions
            .when(side_actions, |a| {
                a.flex_col_reverse().justify_center().gap(px(4.))
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(type_size(12.))
                    .text_color(rgb(colors.text_secondary))
                    .child(tr("请放大面板后允许", "Enlarge to approve")),
            );
    } else if chat.session.review_scroll.max_offset().y > px(0.) && rect.w >= 76. + 380. * scale {
        actions = actions.child(
            div()
                .flex_1()
                .text_size(type_size(12.))
                .text_color(rgb(colors.text_secondary))
                .child(tr("↑ ↓  滚动详情", "↑ ↓  Scroll details")),
        );
    }
    let grant = match message.tool.as_ref().map(|tool| tool.scope) {
        Some(ApprovalScope::Once) => tr("仅允许一次", "Allow once"),
        Some(ApprovalScope::Turn) => tr("本回合允许", "Allow for this turn"),
        None => tr("允许此次操作", "Allow this action"),
    };
    if chat.can_force_end().is_some() {
        actions = actions.child(
            button_with(w, cx, ("decision-force-end", k), Variant::Default)
                .child(tr("强制结束…", "Force End…"))
                .on_click(click(cx, move |s, w, cx| s.request_force_end(k, w, cx))),
        );
    }
    for (allow, label, variant, icon) in [
        (false, tr("拒绝", "Deny"), Variant::Default, Glyph::Ban),
        (true, grant, Variant::Primary, Glyph::Check),
    ] {
        if allow && !readable {
            continue;
        }
        let button = button_with(w, cx, format!("decision-{k}-{nonce}-{allow}"), variant);
        #[cfg(all(feature = "acceptance", windows, debug_assertions))]
        let button = if allow {
            button
        } else {
            button.on_prepaint(move |bounds, _, _| {
                let center = bounds.center();
                crate::acceptance::deny_button(k, nonce, [center.x.into(), center.y.into()]);
            })
        };
        actions = actions.child(
            button
                .justify_center()
                .min_w(type_size(86.))
                .child(glyph(icon, 15.))
                .child(label)
                .on_click(click(cx, move |s, _, _| {
                    if s.chats.get(&k).is_some_and(|c| {
                        c.session.connected
                            && c.session.controller
                            && c.session
                                .decision
                                .as_ref()
                                .is_some_and(|(id, _)| *id == nonce)
                    }) {
                        s.dispatch(Command::Decide(k, nonce, allow));
                    }
                })),
        );
    }
    let mut header = column().gap(px(8.)).flex_shrink_0();
    let mut body = column()
        .id(SharedString::from(format!("decision-body-{k}-{nonce}")))
        .track_scroll(&chat.session.review_scroll)
        .min_h_0()
        .min_w_0()
        .when(!readable, |b| b.flex_1())
        .overflow_scroll()
        .gap(px(8.))
        .text_size(type_size(14.))
        .line_height(relative(1.5));
    if let Some(tool) = &message.tool {
        let (icon, title) = match tool.action {
            ApprovalAction::Command => (Glyph::SquareTerminal, tr("执行命令", "Run command")),
            ApprovalAction::FileChange => (Glyph::Pencil, tr("修改文件", "Modify files")),
            ApprovalAction::Permission => (Glyph::CircleAlert, tr("授予权限", "Grant permission")),
        };
        let scope = match tool.scope {
            ApprovalScope::Once => tr("仅此次", "Once"),
            ApprovalScope::Turn => tr("当前回合", "This turn"),
        };
        header = header
            .child(
                row()
                    .gap(px(10.))
                    .flex_wrap()
                    .child(glyph(icon, 21.).text_color(rgb(colors.accent)))
                    .child(
                        div()
                            .text_size(type_size(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .px(px(9.))
                            .py(px(3.))
                            .rounded(px(crate::theme::radius(cx).sm.into()))
                            .bg(mix(colors.surface, colors.accent, 0.12))
                            .text_color(rgb(colors.accent))
                            .text_size(type_size(12.))
                            .child(scope),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("decision-source-{k}-{nonce}")))
                    .max_h(type_size(44.))
                    .overflow_scroll()
                    .text_size(type_size(13.))
                    .text_color(rgb(colors.text_secondary))
                    .child(format!(
                        "{}{}",
                        tr("请求来源：", "Requested by: "),
                        tool.source
                    )),
            );
    } else {
        header = header.child(div().text_size(type_size(17.)).child(
            if message.heading.is_empty() {
                tr("等待确认", "Decision required").to_owned()
            } else {
                message.heading.clone()
            },
        ));
    }
    let mut pinned_header = Some(header);
    if !readable {
        body = body.children(pinned_header.take());
    }
    if message.tool.is_some() {
        body = body.child(div().flex_shrink_0().child(message.heading.clone()));
    }
    if !message.details.is_empty() {
        body = body.child(
            div()
                .flex_shrink_0()
                .text_color(rgb(colors.text_secondary))
                .child(message.details.clone()),
        );
    }
    if let Some(tool) = &message.tool {
        for field in &tool.fields {
            body = body.child(
                column()
                    .mt(px(6.))
                    .gap(px(5.))
                    .flex_shrink_0()
                    .child(
                        div()
                            .text_size(type_size(12.))
                            .text_color(rgb(colors.text_secondary))
                            .child(field.label.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .p(px(12.))
                            .rounded(px(crate::theme::radius(cx).md.into()))
                            .bg(rgb(colors.panel))
                            .font(mono_font(cx))
                            .text_size(mono(cx, 14.))
                            .child(field.value.clone()),
                    ),
            );
        }
    }
    let body = body.children(decision_feedback(chat, cx));
    div()
        .absolute()
        .inset_0()
        .occlude()
        .bg(rgb(colors.background).opacity(0.68))
        .flex()
        .items_center()
        .justify_center()
        .p(px(if readable { 12. } else { 4. }))
        .child(
            column()
                .w_full()
                .max_w(type_size(600.))
                .when(readable, |card| {
                    card.max_h(px((rect.h - 56.).min(620. * scale)))
                })
                .when(!readable, |card| card.h_full())
                .when(side_actions, |card| card.flex_row())
                .min_h_0()
                .p(px(if readable { 22. } else { 8. }))
                .gap(px(if readable { 18. } else { 8. }))
                .raised(cx)
                .text_color(rgb(colors.text))
                .children(pinned_header)
                .child(body)
                .child(actions),
        )
}

fn decision_feedback(c: &Chat, cx: &App) -> impl Iterator<Item = Div> {
    let colors = crate::theme::colors(cx);
    [
        (c.session.decision_warning.clone(), colors.warning),
        (c.session.decision_error.clone(), colors.error),
    ]
    .into_iter()
    .filter_map(|(message, tone)| {
        message.map(|text| div().flex_shrink_0().text_color(rgb(tone)).child(text))
    })
}

fn compact_trust(c: &Chat, w: &Window) -> bool {
    w.viewport_size().height < px(500.)
        && matches!(
            c.session.decision,
            Some((_, DecisionReview::WorkspaceTrust { .. }))
        )
}

fn workspace_trust(k: Key, c: &Chat, w: &mut Window, cx: &mut Cx) -> Option<Div> {
    let (nonce, DecisionReview::WorkspaceTrust { workspace }) = c.session.decision.as_ref()? else {
        return None;
    };
    if !c.session.controller || !c.session.connected {
        return None;
    }
    let nonce = *nonce;
    let colors = crate::theme::colors(cx);
    let warning = tr(
        "Cursor 可以读取此目录中的文件并执行代码。Cursor 会记住此信任决定，信任范围可能延伸至子目录。此操作不批准任何工具请求。",
        "Cursor can read files and execute code in this directory. Cursor remembers trust, which can extend to subdirectories. This does not approve any tool requests.",
    );
    let cancel = tr("取消", "Cancel");
    let trust = tr("信任并发送", "Trust and send");
    let short = compact_trust(c, w);
    Some(
        column()
            .w_full()
            .max_w(px(CHAT_MAX))
            .flex_shrink_0()
            .text_size(type_size(13.))
            .px(px(12.))
            .py(px(if short { 6. } else { 12. }))
            .gap(px(if short { 4. } else { 8. }))
            .bg(mix(colors.panel, colors.warning, 0.1))
            .inset_stroke(cx)
            .child(
                div()
                    .text_size(type_size(16.))
                    .child(tr("信任此 Cursor 工作区？", "Trust this Cursor workspace?")),
            )
            .child(
                column()
                    .id(("cursor-trust-scope", nonce))
                    .w_full()
                    .max_h(if short {
                        px(70.)
                    } else {
                        (w.viewport_size().height * 0.4).min(px(240.))
                    })
                    .overflow_y_scroll()
                    .gap(px(4.))
                    .child(div().flex_shrink_0().child(warning))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(rgb(colors.accent))
                            .child(workspace.clone()),
                    )
                    .children(decision_feedback(c, cx)),
            )
            .child(
                row()
                    .gap(px(8.))
                    .flex_wrap()
                    .child(
                        button(w, cx, format!("cursor-trust-cancel-{k}-{nonce}"))
                            .child(cancel)
                            .on_click(click(cx, move |s, _, _| {
                                s.dispatch(Command::Decide(k, nonce, false));
                            })),
                    )
                    .child(
                        button(w, cx, format!("cursor-trust-send-{k}-{nonce}"))
                            .child(trust)
                            .on_click(click(cx, move |s, _, _| {
                                s.dispatch(Command::Decide(k, nonce, true));
                            })),
                    )
                    .child(
                        div()
                            .text_color(rgb(colors.text_secondary))
                            .child(tr("Enter/Esc：取消", "Enter/Esc: Cancel")),
                    ),
            ),
    )
}

fn chat_inset(width: f32) -> f32 {
    (width * 0.05).clamp(14., 42.)
}

struct ComposerFrame {
    hint: SharedString,
    actions: Vec<crate::desktop::actions::Button>,
    voice: Option<VoicePreview>,
    active: bool,
}

struct ChatFrame {
    composer: ComposerFrame,
    transcript: content::TranscriptFrame,
    k: Key,
    width: f32,
    height: f32,
    offset: Pixels,
    first_padding: Pixels,
    deck: Deck,
    visible_heights: std::cell::RefCell<Vec<(usize, f32)>>,
    top: Option<Pixels>,
    reading_history: bool,
}

impl ChatFrame {
    fn trim_images(&self, c: &mut Chat, viewport: Size<Pixels>, w: &mut Window, cx: &mut Cx) {
        let height = f32::from(viewport.height);
        if height <= 0. || (!c.gallery.dirty && c.gallery.viewport == height) {
            return;
        }
        c.gallery.viewport = height;
        c.gallery.dirty = false;
        // At the tail, bounds_for_item misses even visible rows. Laying them out again
        // between prepaint and paint consumes Markdown's retained text layouts.
        c.gallery.heights.extend(self.visible_heights.take());
        let mut remaining = height * 3.;
        let mut expired = Vec::new();
        let Some(list) = &c.viewport.list else { return };
        let Some(first) = c.transcript.rows.iter().position(|row| {
            c.transcript.items[row.items.clone()]
                .iter()
                .any(|item| !item.read_images().is_empty())
        }) else {
            return;
        };
        for index in (first..c.transcript.rows.len()).rev() {
            let row = &c.transcript.rows[index];
            if let Some(range) = row.gallery_range() {
                c.gallery
                    .expired(&c.transcript.items[range], remaining, cx, &mut expired);
            } else if remaining < 0. && !row.detail() {
                c.gallery.expired(
                    &c.transcript.items[row.items.clone()],
                    remaining,
                    cx,
                    &mut expired,
                );
            }
            if remaining < 0. || index == first {
                continue;
            }
            // The virtual list may never have visited the tail while reading older messages.
            let measured = list
                .bounds_for_item(index)
                .map(|b| f32::from(b.size.height))
                .or_else(|| c.gallery.heights.get(&index).copied())
                .unwrap_or_else(|| {
                    w.with_element_namespace(("gallery-measure", index), |w| {
                        let mut row = self.render(c, Some(index), w, cx).into_any_element();
                        f32::from(
                            row.layout_as_root(
                                size(
                                    AvailableSpace::Definite(viewport.width),
                                    AvailableSpace::MaxContent,
                                ),
                                w,
                                cx,
                            )
                            .height,
                        )
                    })
                });
            c.gallery.heights.insert(index, measured);
            remaining -= measured;
        }
        if !expired.is_empty() {
            c.evict_images(&expired);
            // This frame already laid out the list before the tail measurement.
            w.request_animation_frame();
        }
    }

    fn render(&self, c: &Chat, row_index: Option<usize>, w: &mut Window, cx: &mut Cx) -> Div {
        let colors = crate::theme::colors(cx);
        let Self {
            k,
            width,
            ref deck,
            ref transcript,
            top: list_top,
            ..
        } = *self;
        let inset = chat_inset(width);
        let footer = row_index.is_none_or(|i| i == c.transcript.rows.len());
        let first = row_index.is_none_or(|i| i == 0);
        let mut stack = column()
            .w_full()
            .max_w(px(CHAT_MAX))
            .relative()
            .left(self.offset)
            .when(row_index.is_none(), |s| s.min_h_full())
            .flex_shrink_0()
            .px(px(inset))
            .when(first, |s| s.pt(self.first_padding))
            .when(footer, |s| {
                s.pb(px(if compact_trust(c, w) { 8. } else { 16. }))
            })
            .gap(px(14.));
        let mut messages = column().flex_shrink_0();
        let empty = c.transcript.items.is_empty() && c.composer.outbox.entries.is_empty();
        if empty && deck.bot.is_some() && c.session.connected {
            stack = stack.child(column().flex_1().justify_center().items_center().min_h(px(60.)).text_color(rgb(colors.text_secondary))
                .child(tr("我可以帮你整理工作区进展，或安排独立会话处理任务。", "I can summarize workspace progress or assign work to independent sessions.")));
        } else if empty {
            stack = stack.child(
                column()
                    .flex_1()
                    .justify_center()
                    .items_center()
                    .gap(px(10.))
                    .min_h(px(100.))
                    .child(images::brand_mark(32., w, cx))
                    .child(
                        div()
                            .text_size(type_size(16.))
                            .child(if c.session.connected {
                                tr(
                                    "想在这个项目中做些什么？",
                                    "What would you like to do in this project?",
                                )
                            } else if c.session.connection_error.is_some() {
                                tr("无法打开会话", "Could not open session")
                            } else {
                                tr("正在连接 e-server…", "Connecting to e-server…")
                            }),
                    )
                    .child(
                        div()
                            .max_w_full()
                            .text_size(type_size(12.))
                            .text_color(rgb(colors.text_secondary))
                            .truncate()
                            .child(c.session.info.cwd.display().to_string()),
                    ),
            );
        } else if !c.transcript.items.is_empty() && (!footer || first) {
            messages = messages.child(content::transcript(transcript, c, row_index, deck, w, cx));
        }
        if !footer {
            return stack.child(messages);
        }
        if transcript.responding {
            let scroll = c.viewport.scroll.clone();
            let animate = transcript.animate;
            let (gap, indicator) = content::responding(c, &transcript.clock, cx);
            let mut indicator = indicator.into_any_element();
            messages = messages.child(
                canvas(
                    move |bounds, w, cx| {
                        // Ease only the visible displacement after automatic scrolling.
                        let top = list_top.unwrap_or_else(|| scroll.bounds().top());
                        let target = f32::from(bounds.top() - top);
                        let y = w.with_global_id(("working-y", k).into(), |id, w| {
                            w.with_element_state(id, |state, w| {
                                let mut y = state.unwrap_or_else(|| Transition::new(target));
                                (y.sample(target, 160., animate, w), y)
                            })
                        });
                        let origin =
                            point(bounds.left(), top + px(y.clamp(target - 14., target + 14.)));
                        indicator.prepaint_as_root(
                            origin,
                            bounds.size.map(AvailableSpace::Definite),
                            w,
                            cx,
                        );
                        indicator
                    },
                    |_, mut indicator, w, cx| indicator.paint(w, cx),
                )
                .mt(gap)
                .h(mono(cx, content::ACTIVITY_HEIGHT))
                .flex_shrink_0(),
            );
        }
        let outgoing = content::outgoing(transcript, c, deck, w, cx);
        if outgoing.is_some() || transcript.responding || (first && !c.transcript.rows.is_empty()) {
            stack = stack.child(messages.children(outgoing));
        } else if !first {
            stack = stack.pt(px(14.));
        }
        if let Some(recovery) = recovery_bar(k, c, w, cx) {
            stack = stack.child(recovery);
        }
        if !transcript.responding
            && !c.has_questions()
            && c.session.status == Status::Blocked
            && c.session.recovery == Default::default()
        {
            stack = stack.child(
                row()
                    .gap(px(8.))
                    .text_color(rgb(colors.error))
                    .child(status(("chat-status", k), c.session.status, false, w, cx))
                    .child(tr("需要处理", "Needs attention")),
            );
        }
        if !empty && row_index.is_none() {
            stack = stack.child(div().flex_1());
        }
        stack = stack
            .children(c.session.connection_error.as_ref().map(|msg| {
                row()
                    .gap(px(8.))
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(rgb(colors.error))
                            .child(msg.clone()),
                    )
                    .child(
                        button(w, cx, format!("reconnect-{k}"))
                            .child(tr("重新连接", "Reconnect"))
                            .on_click(click(cx, move |s, _, _| s.reconnect(k))),
                    )
            }))
            .children(c.composer.delivery_warning.as_ref().map(|msg| {
                div()
                    .flex_shrink_0()
                    .text_color(rgb(colors.warning))
                    .child(msg.clone())
            }));
        if c.session.decision.is_none() {
            stack = stack.children(decision_feedback(c, cx));
        }
        if let Takeover::Failed(reason) = &c.session.takeover {
            stack = stack.child(div().text_color(rgb(colors.error)).child(reason.clone()));
        }
        stack.child(
            column()
                .w_full()
                .flex_shrink_0()
                .gap(px(6.))
                .children(
                    deck.bot
                        .as_ref()
                        // The sidebar also counts assignments running in other sessions.
                        .filter(|_| c.session.status.session_working())
                        .and_then(|bot| bot.tail(k, w, cx))
                        .map(|badge| badge.mt(px(24.)).h(px(20.))),
                )
                .children(queue::strip(k, c, w, cx))
                .when(deck.bot.is_none(), |column| {
                    column.children(child_rows(k, c, &transcript.callbacks, w, cx))
                })
                .children(questions::panel(k, c, size(width, self.height), w, cx))
                .child(if c.session.observing() {
                    takeover_bar(k, &c.session.takeover, w, cx)
                } else {
                    composer(k, c, deck, &self.composer, w, cx)
                })
                .when(self.reading_history, |footer| {
                    // A focused composer re-entering after resize asks to reveal its caret.
                    // Retrying list prepaint would register the same accessibility nodes twice.
                    footer.child(
                        canvas(
                            |_, w, _| {
                                let _ = w.take_autoscroll();
                            },
                            |_, _, _, _| {},
                        )
                        .absolute(),
                    )
                }),
        )
    }
}

fn recovery_bar(k: Key, chat: &Chat, w: &mut Window, cx: &Cx) -> Option<Div> {
    use e_native_ui::components::action::{Variant, button_with};
    use e_runtime::shared_session::RecoveryState::*;
    let message = match chat.session.recovery {
        Ready | FreshSend => return None,
        NeedsEnd => tr(
            "上次操作的结果未知。发送新消息不会重试上次操作。",
            "The previous outcome is unknown. Sending a new message won't retry that operation.",
        ),
        CleanupUnconfirmed => tr(
            "无法确认先前的任务已停止。可以发送新消息，先前的任务不会重试。",
            "Previous work may still be running. You can send a new message without retrying it.",
        ),
    };
    let colors = crate::theme::colors(cx);
    let close = button_with(w, cx, ("recovery-close", k), Variant::Default)
        .child(tr("关闭标签页", "Close tab"))
        .on_click(click(cx, move |s, w, cx| s.request_close(k, w, cx)));
    let force = chat.can_force_end().map(|_| {
        button_with(w, cx, ("recovery-force", k), Variant::Default)
            .child(tr("强制结束…", "Force End…"))
            .on_click(click(cx, move |s, w, cx| s.request_force_end(k, w, cx)))
    });
    Some(
        column()
            .flex_shrink_0()
            .gap(px(6.))
            .text_color(rgb(colors.warning))
            .child(message)
            .child(row().gap(px(8.)).child(close).children(force)),
    )
}

pub(super) fn command_cursor() -> (bool, Duration) {
    let phase = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
        % 1200;
    let visible = phase < 720;
    let next = if visible { 720 } else { 1200 };
    (visible, Duration::from_millis(next - phase))
}

fn command_icon(cx: &App) -> Div {
    let cursor = cx.reduce_motion() || command_cursor().0;
    // Clip only the underscore, keeping the terminal prompt and row aligned.
    row().size(px(14.)).flex_shrink_0().child(
        div()
            .overflow_hidden()
            .w(px(if cursor { 14. } else { 6. }))
            .h(px(14.))
            .child(
                svg()
                    .path(Glyph::Terminal.path())
                    .size(px(14.))
                    .flex_none()
                    .text_color(rgb(crate::theme::colors(cx).text_muted)),
            ),
    )
}

const STRIP_ROW_HEIGHT: f32 = 22.;

fn child_rows(
    k: Key,
    c: &Chat,
    callbacks: &content::callback::Frame,
    w: &mut Window,
    cx: &Cx,
) -> Option<Div> {
    let live = c.session.children.iter().enumerate().map(|(i, child)| {
        let siblings = &c.session.children;
        let group = child.task.group.as_ref();
        let previous = group.is_some()
            && siblings[..i].last().and_then(|row| row.task.group.as_ref()) == group;
        let next =
            group.is_some() && siblings.get(i + 1).and_then(|row| row.task.group.as_ref()) == group;
        (
            child.task.task.clone(),
            (child.task.clone(), child.waiting, previous, next),
        )
    });
    let slots = effects::slots(("children-motion", k), live, true, w, cx);
    if slots.is_empty() && !c.session.callbacks_paused {
        return None;
    }
    let colors = crate::theme::colors(cx);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let mut rows = column().w_full().flex_shrink_0().text_size(type_size(12.));
    if c.session.callbacks_paused {
        rows = rows.child(
            row()
                .w_full()
                .px(px(8.))
                .gap(px(8.))
                .h(type_size(STRIP_ROW_HEIGHT))
                .text_color(rgb(colors.text_secondary))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(tr("后台结果不会自动唤醒会话", "Background wake-ups paused")),
                )
                .when(c.session.connected && c.session.controller, |line| {
                    line.child(
                        div()
                            .id(("resume-callbacks", k))
                            .flex_shrink_0()
                            .cursor_pointer()
                            .text_color(rgb(colors.accent))
                            .child(tr("继续处理", "Resume"))
                            .on_click(click(cx, move |s, _, _| {
                                s.dispatch(Command::ResumeCallbacks(k));
                            })),
                    )
                }),
        );
    }
    for effects::SlotFrame {
        key: id,
        data: (task, waiting, previous, next),
        opacity,
        extent,
        active,
    } in slots
    {
        let flying = callbacks.flying(&id);
        let returning = task.returning();
        if !active && returning && !flying {
            continue;
        }
        let can_act = active && c.session.connected && c.session.controller;
        let watching = task.watch_target.is_some();
        let icon = if returning {
            content::callback::marker(
                content::callback::Marker::for_task(task.command, watching),
                colors.warning,
                cx,
            )
        } else if watching {
            row()
                .flex_none()
                .justify_center()
                .child(glyph(Glyph::Eye, 14.).text_color(rgb(colors.text_muted)))
        } else if waiting {
            status_icon(Status::Blocked, cx)
        } else if task.command {
            row().flex_none().justify_center().child(command_icon(cx))
        } else {
            status_icon(Status::Working, cx)
        };
        let state = if returning {
            tr("排队中", "Queued")
        } else if watching {
            tr("等待中", "Watching")
        } else if waiting {
            tr("等待输入", "Waiting for input")
        } else if task.retrying {
            tr("重试中", "Retrying")
        } else {
            tr("运行中", "Running")
        };
        let color = w.with_element_namespace(k, |w| {
            let blocked = effects::fade(format!("child-blocked:{id}"), waiting, 150., w, cx);
            let retry = effects::fade(format!("child-retry:{id}"), task.retrying, 150., w, cx);
            mix(colors.text_secondary, colors.warning, retry)
                .blend(rgb(colors.error).opacity(blocked))
        });
        let model = task
            .model
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{} · {}", task.backend.name(), tr("默认", "Default")));
        rows = rows.child(
            div()
                .flex_none()
                .overflow_hidden()
                .opacity(if flying { 0. } else { opacity })
                .h(type_size(STRIP_ROW_HEIGHT) * extent)
                .child(
                    row()
                        .relative()
                        .w_full()
                        .pl(px(content::ACTIVITY_PADDING))
                        .when(active, |line| {
                            line.child(callbacks.capture(id.clone()).absolute().inset_0())
                        })
                        .h(type_size(STRIP_ROW_HEIGHT))
                        .text_color(rgb(colors.text_secondary))
                        .when(active && (previous || next), |line| {
                            content::connect_markers(line, previous, next, cx)
                        })
                        .child(content::activity_icon(icon, cx))
                        .child(
                            div()
                                .max_w(relative(if watching { 0.6 } else { 0.35 }))
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(colors.text))
                                .child(task.label.clone())
                                .id(SharedString::from(format!("task-title-{k}-{id}")))
                                .when_some(
                                    task.watch_target
                                        .clone()
                                        .filter(|_| active && c.remote.is_none()),
                                    |title, target| {
                                        title
                                            .cursor_pointer()
                                            .hover(|s| s.text_color(rgb(colors.accent)))
                                            .on_click(click(cx, move |s, w, cx| {
                                                s.open_assignment(&target, w, cx)
                                            }))
                                    },
                                ),
                        )
                        .child(div().ml(px(8.)).flex_1().min_w_0().truncate().map(|line| {
                            if watching {
                                line.into_any_element()
                            } else if let Some(path) =
                                task.command_log.clone().filter(|_| c.remote.is_none())
                            {
                                line.id(SharedString::from(format!("command-log-{k}-{id}")))
                                    .cursor_pointer()
                                    .child(tr("查看日志", "Open log"))
                                    .on_click(move |_, _, cx| cx.reveal_path(&path))
                                    .into_any_element()
                            } else {
                                line.child(model).into_any_element()
                            }
                        }))
                        .child(
                            div()
                                .mx(px(8.))
                                .flex_shrink_0()
                                .font(mono_font(cx))
                                .text_size(mono(cx, 11.))
                                .child(elapsed_label(
                                    task.finished_unix_ms
                                        .unwrap_or(now)
                                        .saturating_sub(task.started_unix_ms)
                                        / 1000,
                                )),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .when(can_act, |state| state.mr(px(8.)))
                                .text_color(color)
                                .child(state),
                        )
                        .when(can_act, |line| {
                            let id = task.task.clone();
                            line.child(
                                tool(
                                    w,
                                    cx,
                                    SharedString::from(format!(
                                        "{}-child-{k}-{id}",
                                        if returning { "discard" } else { "cancel" }
                                    )),
                                    if returning {
                                        Glyph::Close
                                    } else {
                                        Glyph::Square
                                    },
                                    format!(
                                        "{}: {}",
                                        if returning {
                                            tr("丢弃回调", "Discard callback")
                                        } else if watching {
                                            tr("取消等待（不停止目标会话）", "Cancel watch only")
                                        } else if task.command {
                                            tr("停止命令", "Stop command")
                                        } else {
                                            tr("停止子代理", "Stop child agent")
                                        },
                                        task.label
                                    ),
                                )
                                .on_click(click(
                                    cx,
                                    move |s, _, _| {
                                        s.dispatch(if returning {
                                            Command::DiscardCallback(k, id.clone())
                                        } else {
                                            Command::CancelChild(k, id.clone())
                                        });
                                    },
                                )),
                            )
                        }),
                ),
        );
    }
    Some(rows)
}

fn toolbar_emphasis(k: Key, active: bool, w: &mut Window, cx: &App) -> f32 {
    w.with_global_id(("composer-emphasis", k).into(), |id, w| {
        w.with_element_state(id, |state: Option<(bool, f32, Instant)>, w| {
            let now = Instant::now();
            let target = f32::from(active);
            let (brightening, phase, last) = state.unwrap_or((active, target, now));
            let phase = if cx.reduce_motion() {
                target
            } else {
                let duration = if brightening { 0.2 } else { -0.15 };
                (phase + (now - last).as_secs_f32() / duration).clamp(0., 1.)
            };
            if phase != target {
                w.request_animation_frame();
            }
            // Running the same curve backwards gives an ease-in exit without a jump on reversal.
            (1. - (1. - phase).powi(2), (active, phase, now))
        })
    })
}

fn takeover_bar(k: Key, state: &Takeover, w: &mut Window, cx: &Cx) -> Div {
    let size = ControlSize::Large;
    let bar = row().composer(cx).justify_center().py(px(TOOL_INSET));
    if matches!(state, Takeover::Pending) {
        bar.child(
            size.apply(row(), cx)
                .gap(px(6.))
                .text_color(rgb(crate::theme::colors(cx).text_secondary))
                .child(glyph(Glyph::LoaderCircle, 16.))
                .child(tr("接管中…", "Taking control…")),
        )
    } else {
        bar.child(
            sized_button(w, cx, ("control", k), Variant::Ghost, size)
                .tab_index(0)
                .child(glyph(Glyph::MousePointerClick, 16.))
                .child(tr("接管会话", "Take control"))
                .on_click(click(cx, move |s, w, cx| s.take_control(k, w, cx))),
        )
    }
}

fn composer(
    k: Key,
    c: &Chat,
    deck: &Deck,
    frame: &ComposerFrame,
    w: &mut Window,
    cx: &mut Cx,
) -> Div {
    let voice = frame.voice.as_ref();
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    let width = deck.width;
    let hover: std::collections::BTreeMap<_, _> = c
        .composer
        .attachments
        .files
        .keys()
        .copied()
        .map(|id| {
            let t = w.with_element_namespace(k, |w| {
                effects::fade(
                    ("attachment-hover", id),
                    c.composer.attachments.hover == Some(id),
                    files::HOVER_MS,
                    w,
                    cx,
                )
            });
            (id, t)
        })
        .collect();
    let files = deck.draft(k, &c.composer.attachments, &hover, w, cx);
    let editor = c.composer.editor.as_ref().unwrap();
    let busy = c.offers_main_stop();
    let voice_blocks_send = voice.is_some() && !busy;
    let send_blocker = c.send_blocker();
    let sendable = !voice_blocks_send && send_blocker.is_none();
    let route = c.route();
    let model = route.model.as_ref().map_or_else(
        || route.backend.display_name().to_owned(),
        |m| m.model.clone(),
    );
    let model_alpha = effects::changed(
        ("composer-model", k),
        (route.backend, model.clone()),
        150.,
        w,
        cx,
    );
    let attach_label = tr("添加附件", "Attach files");
    let size = InputSize::default();
    let emphasis = toolbar_emphasis(k, frame.active, w, cx);
    let secondary_opacity = 0.65 + 0.35 * emphasis;
    let secondary = |group: Div| group.opacity(secondary_opacity);
    let mut controls = row()
        .min_w_0()
        .gap(px(4.))
        .map(secondary)
        .child(
            icon_button(w, cx, ("attach", k))
                .aria_label(attach_label)
                .tooltip(e_native_ui::components::tooltip(attach_label))
                .child(glyph(Glyph::Plus, 16.))
                .on_click(click(cx, move |s, w, cx| s.choose(Some(k), w, cx))),
        )
        .child(div().w(px(1.)).h(px(13.)).mx(px(5.)).bg(rgb(colors.border)))
        .child(
            menus::picker_button(w, cx, ("model", k), Menu::Models(k))
                .max_w(px((width * 0.46).clamp(78., 220.)))
                .child(
                    agent_mark(route.backend)
                        .text_color(rgb(colors.text_secondary))
                        .size(px(15.))
                        .opacity(0.55 + 0.45 * model_alpha),
                )
                .child(
                    div()
                        .truncate()
                        .opacity(0.55 + 0.45 * model_alpha)
                        .child(model),
                )
                .child(glyph(Glyph::ChevronDown, 11.)),
        );
    if let Some(model) = &route.model
        && width > 320.
    {
        let effort = model
            .reasoning_effort
            .clone()
            .unwrap_or_else(|| tr("默认", "Default").into());
        let t = effects::changed(("composer-effort", k), effort.clone(), 150., w, cx);
        controls = controls.child(
            menus::picker_button(w, cx, ("effort", k), Menu::Effort(k))
                .child(div().opacity(0.55 + 0.45 * t).child(effort))
                .child(glyph(Glyph::ChevronDown, 11.)),
        );
    }
    if c.remote.is_none()
        && c.session.controller
        && c.session.connected
        && let Some(permissions) = c.session.permissions
    {
        let label = menus::permission_label(permissions.effective());
        let label_width = if route.model.is_some() { 580. } else { 420. };
        let show_label = width >= label_width * (f32::from(w.rem_size()) / 16.).max(1.);
        let title = if permissions.session.is_none() {
            tr("会话权限（跟随默认）", "Session permissions (default)")
        } else {
            tr("会话权限", "Session permissions")
        };
        let hint = format!("{title}: {label}");
        controls = controls.child(
            menus::picker_button(w, cx, ("permissions", k), Menu::Permissions(k))
                .aria_label(hint.clone())
                .tooltip(e_native_ui::components::tooltip(hint))
                .flex_shrink_0()
                .child(glyph(Glyph::Settings2, 15.))
                .when(show_label, |b| {
                    b.child(label).child(glyph(Glyph::ChevronDown, 11.))
                }),
        );
    }
    let (mic, mic_label) = match voice {
        None => (Glyph::Mic, tr("语音输入", "Voice input").into()),
        Some(v) if v.recording() => (Glyph::Square, tr("结束录音", "Finish recording").into()),
        Some(v) => (Glyph::LoaderCircle, v.label.clone()),
    };
    let processing = voice.is_some_and(|v| !v.recording());
    let (send, over) = interactive(("send", k), w, cx);
    let t = effects::fade(("busy", k), busy, 140., w, cx);
    let enabled = effects::fade(("enabled", k), sendable || busy, 140., w, cx);
    let icon = |g, opacity| {
        row()
            .absolute()
            .inset_0()
            .justify_center()
            .opacity(opacity)
            .child(glyph(g, 18.))
    };
    let send_color = mix(colors.activity_detail, colors.accent, emphasis * enabled)
        .blend(mix(colors.accent, colors.error, 0.35).opacity(t));
    let tools = row()
        .mx(px(TOOL_INSET) - size.input_px())
        .gap(px(4.))
        .text_color(rgb(colors.text_secondary))
        .child(
            controls.when_some(c.session.context.clone(), |group, label| {
                group.child(
                    div()
                        .flex_shrink_0()
                        .ml(px(6.))
                        .text_size(type_size(12.))
                        .child(label),
                )
            }),
        )
        .child(div().flex_1())
        .when(!frame.actions.is_empty(), |tools| {
            let reserve = if route.model.is_some() { 540. } else { 370. };
            let reserve = reserve * (f32::from(w.rem_size()) / 16.).max(1.)
                + if c.session.context.is_some() { 65. } else { 0. };
            tools.child(actions::toolbar(
                k,
                &frame.actions,
                width - reserve,
                secondary_opacity,
                w,
                cx,
            ))
        })
        .child(
            div()
                .size(px(TOOL_HEIGHT))
                .flex_shrink_0()
                .when(voice.is_none(), secondary)
                .child(
                    icon_button(w, cx, ("dictate", k))
                        .aria_label(mic_label.clone())
                        .tooltip(e_native_ui::components::tooltip(mic_label))
                        .child(
                            svg()
                                .path(mic.path())
                                .size(px(16.))
                                .text_color(rgb(if voice.is_some() {
                                    colors.link_hover
                                } else {
                                    colors.text_secondary
                                }))
                                .when(processing && !cx.reduce_motion(), |icon| {
                                    icon.with_timed_transformation(TimedTransformation::rotation(
                                        Duration::from_millis(1200),
                                        Transformation::default(),
                                    ))
                                }),
                        )
                        .on_mouse_down(MouseButton::Left, |_, w, cx| {
                            w.prevent_default();
                            cx.stop_propagation();
                        })
                        .when(processing, |button| button.cursor_default())
                        .when(!processing, |button| {
                            button.on_click(click(cx, move |s, w, cx| {
                                s.toggle_voice(k, false, w, cx)
                            }))
                        }),
                ),
        )
        .child(
            send.relative()
                .when_some(send_blocker.filter(|_| !busy), |button, reason| {
                    button
                        .aria_label(reason)
                        .tooltip(e_native_ui::components::tooltip(reason))
                })
                .when(voice_blocks_send, |button| {
                    button.on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                })
                .flex_shrink_0()
                .size(px(32.))
                .rounded_full()
                .justify_center()
                .bg(send_color.blend(rgb(colors.text).opacity(over * enabled * 0.22)))
                .text_color(rgb(colors.background))
                .opacity(0.5 + 0.5 * enabled)
                .when(t < 1., |el| el.child(icon(Glyph::ArrowUp, 1. - t)))
                .when(t > 0., |el| el.child(icon(Glyph::Square, t)))
                .when(sendable || busy, |button| {
                    button.cursor_pointer().on_click(click(cx, move |s, w, cx| {
                        if !s
                            .chats
                            .get(&k)
                            .is_some_and(|c| c.offers_main_stop() == busy)
                        {
                            return;
                        }
                        if busy {
                            s.dispatch(Command::StopMain(k));
                        } else {
                            s.send(k, e_runtime::prompt_queue::PromptDelivery::Asap, w, cx);
                        }
                    }))
                }),
        );
    let field = column()
        .id(("composer-field", k))
        .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
        .on_hover(cx.listener(move |s, over: &bool, _, cx| {
            s.composer_activity.hover(k, *over, cx);
        }))
        .on_mouse_up(
            MouseButton::Right,
            cx.listener(move |_, _, w, cx| {
                let view = cx.weak_entity();
                w.defer(cx, move |w, cx| {
                    let _ = view.update(cx, |s, cx| {
                        if s.context_menu.is_none()
                            && let Some(editor) =
                                s.chats.get(&k).and_then(|c| c.composer.editor.clone())
                        {
                            s.editor_menu(&editor.into(), w, cx);
                        }
                    });
                });
            }),
        )
        .flex_shrink_0()
        .composer(cx)
        .px(size.input_px())
        .py(px(TOOL_INSET))
        .when_some(c.composer.feedback.as_ref(), |el, feedback| {
            let (icon, tone, _) = super::toasts::severity(feedback.notice.level, cx);
            el.child(
                row()
                    .items_start()
                    .mx(size.input_px())
                    .mb(px(4.))
                    .gap(px(6.))
                    .text_size(type_size(12.))
                    .text_color(rgb(tone))
                    .child(div().flex_none().child(glyph(icon, 13.)))
                    .child(
                        div()
                            .min_w_0()
                            .text_ellipsis()
                            .line_clamp(2)
                            .child(feedback.notice.text.clone()),
                    ),
            )
        })
        .when_some(voice, |el, v| {
            el.child(v.strip(k, w, cx))
                .when(editor.read(cx).text().len() > 0, |el| {
                    el.child(
                        div()
                            .mx(size.input_px())
                            .mt(px(4.))
                            .text_color(rgb(colors.text_secondary))
                            .truncate()
                            .child(v.label.clone()),
                    )
                })
        })
        .capture_action(cx.listener(move |s, _: &base::input::Paste, w, cx| {
            cx.stop_propagation();
            w.prevent_default();
            if s.viewer.is_none() {
                s.paste_attachment(k, w, cx);
            }
        }))
        .child(hinted_textarea(
            div()
                .mb(px(8.))
                .when(voice.is_none() && !compact_trust(c, w), |el| {
                    el.min_h(px(48.))
                })
                .cursor_text()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, _, w, cx| {
                        if let Some(editor) = &s.chats[&k].composer.editor {
                            cx.focus_view(editor, w);
                        }
                    }),
                ),
            editor,
            voice.map_or_else(
                || {
                    if c.has_questions() {
                        tr(
                            "可先写草稿，提交回答后再发送",
                            "Draft a message; send after answering",
                        )
                        .into()
                    } else {
                        frame.hint.clone()
                    }
                },
                |v| v.label.clone(),
            ),
            size,
            cx,
            |textarea| {
                textarea
                    .context_menu(menus::text_context(cx, editor.clone()))
                    .on_token_hover(citations::token_hover(k, editor.clone(), cx))
                    .on_token_click(citations::token_click(k, editor.clone(), cx))
                    .token(move |token, _, cx| {
                        if token.token().id().starts_with(citations::TOKEN) {
                            return citations::chip(
                                token.token().label().clone(),
                                token.line_height(),
                                token.available_width(),
                                token.is_selected(),
                                true,
                                cx,
                            )
                            .into_any_element();
                        }
                        let id = files::reference(token.token());
                        row()
                            .h(token.line_height())
                            .max_w(token.available_width())
                            .px(px(5.))
                            .rounded(px(radius.sm.into()))
                            .bg(mix(
                                colors.activity,
                                colors.active,
                                if token.is_selected() {
                                    1.
                                } else {
                                    id.and_then(|id| hover.get(&id).copied())
                                        .unwrap_or_default()
                                },
                            ))
                            .text_color(rgb(if id.is_some() {
                                colors.accent
                            } else {
                                colors.text
                            }))
                            .child(div().truncate().child(token.token().label().clone()))
                            .id(("inline-label", token.range().start))
                            .when_some(token.token().id().strip_prefix("file:"), |label, path| {
                                label.tooltip(e_native_ui::components::tooltip(path.to_owned()))
                            })
                            .into_any_element()
                    })
            },
        ))
        .child(tools);
    column().flex_shrink_0().children(files).child(field)
}
fn detail(k: Key, c: &Chat, full: bool, mask_sensitive: bool, w: &mut Window, cx: &mut Cx) -> Div {
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    zone!("Preview.Render");
    let frame = content::preview_frame(k, c, w, cx);
    let displayed = frame.index;
    let item = displayed.and_then(|idx| c.transcript.items.get(idx));
    let path = frame.path.as_ref();
    let mut head = row()
        .mx(px(12.))
        .mt(px(9.))
        .min_h(px(36.))
        .pl(px(12.))
        .pr(px(6.))
        .flex_shrink_0()
        .gap(px(5.))
        .rounded(px(radius.lg.into()))
        .bg(mix(colors.panel, colors.surface, 0.5))
        .inset_stroke(cx);
    if mask_sensitive
        && item.is_some_and(content::protected)
        && (!c.preview.sensitive_revealed || displayed != c.selected_index())
    {
        let token = displayed.map(|i| c.transcript.index.token(i));
        let reveal = move |s: &mut Desktop, _: &mut Window, _: &mut Cx| {
            if let Some(chat) = s.chats.get_mut(&k)
                && chat.preview.selected == token
            {
                chat.preview.sensitive_revealed = true;
            }
        };
        return column()
            .w_full()
            .flex_1()
            .overflow_hidden()
            .child(
                head.child(
                    div()
                        .id(("reveal-preview", k))
                        .cursor_pointer()
                        .on_click(click(cx, reveal))
                        .flex_1()
                        .truncate()
                        .text_size(type_size(12.))
                        .text_color(rgb(colors.text_secondary))
                        .child(tr(
                            "敏感信息已遮蔽 · 单击查看",
                            "Sensitive content hidden · Click to reveal",
                        )),
                )
                .child(panels::size_control(k, full, w, cx)),
            )
            .child(
                div()
                    .id(("masked-preview", k))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        frame
                            .masked_body(cx)
                            .id(("masked-lines", k))
                            .cursor_pointer()
                            .on_click(click(cx, reveal)),
                    ),
            );
    }
    head = head.child(
        div()
            .flex_1()
            .truncate()
            .text_size(type_size(12.))
            .when(matches!(item, Some(crate::port::Item::Tool { .. })), |s| {
                s.font(mono_font(cx))
                    .text_size(mono(cx, 13.))
                    .line_height(relative(1.25))
            })
            .when(path.is_some(), |s| s.child(tr("读取", "Read")))
            .children(
                item.filter(|_| path.is_none())
                    .map(|item| match c.preview.edit.as_ref() {
                        Some(edit) if c.transcript.index.current(edit.owner) == displayed => {
                            div().child(edit.path.clone()).into_any_element()
                        }
                        _ => content::title(item, cx),
                    }),
            ),
    );
    if let Some(path) = path {
        let path = path.clone();
        head = head.child(
            tool(w, cx, ("copy", k), Glyph::Copy, tr("复制路径", "Copy path"))
                .on_click(click(cx, move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
                })),
        );
    } else if let Some(i) = displayed
        && (c.remote.is_none()
            || !matches!(item, Some(crate::port::Item::Tool { .. }))
            || frame.remote_copy.is_some())
    {
        let source = c.transcript.index.source(i);
        let remote = frame.remote_copy.clone();
        head = head.child(
            tool(
                w,
                cx,
                ("copy", k),
                Glyph::Copy,
                tr("复制原文", "Copy original text"),
            )
            .on_click(click(cx, move |s, _, cx| {
                if let Some(c) = s.chats.get(&k) {
                    content::copy(c, source, remote.as_ref(), cx);
                }
            })),
        );
    }
    let preview_menu = || {
        let source = displayed.map(|i| c.transcript.index.source(i));
        let path = path.cloned();
        let remote = frame.remote_copy.clone();
        cx.listener(move |s, _: &MouseUpEvent, w, cx| {
            cx.stop_propagation();
            if let Some(source) = source {
                s.preview_context(k, source, path.clone(), remote.clone(), w, cx);
            }
        })
    };
    head = head
        .on_mouse_up(MouseButton::Right, preview_menu())
        .child(panels::size_control(k, full, w, cx));
    let mut panel = column()
        .text_size(type_size(13.))
        .w_full()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .child(head);
    if let Some(path) = path {
        return panel.child(
            div()
                .id(("read-path", k))
                .on_mouse_up(MouseButton::Right, preview_menu())
                .track_scroll(&c.preview.detail)
                .flex_1()
                .min_h_0()
                .overflow_scroll()
                .p(px(22.))
                .font(mono_font(cx))
                .text_size(mono(cx, 13.))
                .line_height(relative(1.25))
                .cursor_text()
                .child(base::SelectableText::new("path", path.clone())),
        );
    }
    if let Some(i) = item {
        panel = panel.child(
            div()
                .id(("detail", k))
                .flex_1()
                .min_h_0()
                .occlude()
                .on_mouse_up(MouseButton::Right, preview_menu())
                .capture_any_mouse_down(cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    if e.button == MouseButton::Left {
                        s.focus_preview(k, w, cx)
                    }
                }))
                .overflow_scroll()
                .track_scroll(&frame.scroll)
                .child(content::detail(k, i, c, &frame, w, cx)),
        );
    } else {
        panel = panel.child(
            row()
                .flex_1()
                .justify_center()
                .text_color(rgb(colors.text_muted))
                .child(tr(
                    "选择工具调用或消息以预览",
                    "Select a tool call or message to preview",
                )),
        );
    }
    panel
}
