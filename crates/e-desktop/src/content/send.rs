use super::*;
use crate::{
    attachments::Card,
    desktop::{Chat, Desktop},
    port::Key,
    ui::Deck,
};
use std::time::Instant;

pub(crate) struct SendFlight {
    token: usize,
    submission: Option<u64>,
    started: Instant,
}

pub(crate) struct BubbleFrame {
    token: usize,
    submission: Option<u64>,
    progress: f32,
}

impl SendFlight {
    pub fn new(token: usize) -> Self {
        Self {
            token,
            submission: None,
            started: Instant::now(),
        }
    }

    pub fn accept(&mut self, token: usize, submission: Option<u64>) {
        if self.token == token {
            self.submission = submission;
        }
    }

    pub fn frame(slot: &mut Option<Self>, window: &mut Window) -> Option<BubbleFrame> {
        let flight = slot.as_ref()?;
        let t = flight.started.elapsed().as_secs_f32() / 0.2;
        if t >= 1. {
            *slot = None;
            return None;
        }
        window.request_animation_frame();
        Some(BubbleFrame {
            token: flight.token,
            submission: flight.submission,
            progress: 1. - (1. - t).powi(3),
        })
    }
}

pub(super) enum Kind<'a> {
    User,
    Aside,
    Skill(&'a str, &'a Preview),
}

pub(super) struct Bubble<'a> {
    pub key: Key,
    pub token: usize,
    pub order: usize,
    pub message: &'a str,
    pub cards: &'a [Card],
    pub kind: Kind<'a>,
    pub flight: Option<&'a BubbleFrame>,
}

impl Bubble<'_> {
    pub fn render(
        self,
        chat: &Chat,
        deck: &Deck,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Stateful<Div> {
        let Self {
            key,
            token,
            order,
            message,
            cards,
            kind,
            flight,
        } = self;
        let colors = crate::theme::colors(cx);
        let body = window.with_element_namespace(("message-body", key), |window| {
            shared_body(token, message, window)
        });
        let mut bubble = v_flex()
            .id(("bubble", token))
            .max_w(relative(Deck::BUBBLE_FRACTION))
            .min_w_0()
            .when_some(flight, |el, frame| {
                el.relative()
                    .top(px(32. * (1. - frame.progress)))
                    .opacity(0.38 + 0.62 * frame.progress)
            });
        if !cards.is_empty() {
            bubble = bubble.child(
                window.with_element_namespace(format!("sent-files:{key}:{token}"), |window| {
                    deck.sent_cards(cards, window, cx)
                }),
            );
        }
        let sent = matches!(kind, Kind::User)
            .then(|| crate::ui::citations::sent(key, token, message, &chat.session.info.id, cx))
            .flatten();
        let copy_body: SharedString = if sent.is_some() {
            e_runtime::reply_citations::visible_text(&body)
                .into_owned()
                .into()
        } else {
            body.clone()
        };
        let mut surface = div()
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(move |s, _, w, cx| {
                    cx.stop_propagation();
                    if !copy_body.is_empty() {
                        s.message_context(
                            key,
                            tr("复制消息", "Copy message"),
                            copy_body.clone(),
                            w,
                            cx,
                        );
                    }
                }),
            )
            .min_w_0()
            .px(px(18.))
            .py(px(13.));
        surface =
            match kind {
                Kind::User => surface.bubble(cx),
                Kind::Aside => surface.aside_bubble(false, cx),
                Kind::Skill(name, preview) => surface.bubble(cx).child(
                    target(token, preview)
                        .text_size(type_size(13.))
                        .child(skill_identity(
                            name,
                            None,
                            colors,
                            rgb(colors.activity_detail),
                        )),
                ),
            };
        if !message.is_empty() {
            surface = surface.child(
                div().cursor_text().child(match sent {
                    Some(view) => view.into_any_element(),
                    None => base::SelectableText::new("message", body)
                        .document_order(order as u64)
                        .into_any_element(),
                }),
            );
        }
        bubble.child(surface)
    }
}

impl BubbleFrame {
    pub(super) fn matches(&self, submission: Option<u64>) -> bool {
        self.submission.is_some() && self.submission == submission
    }
}

pub(crate) fn outgoing(
    frame: &TranscriptFrame,
    chat: &Chat,
    deck: &Deck,
    w: &mut Window,
    cx: &mut Context<Desktop>,
) -> Option<Div> {
    let mut bubbles = chat
        .composer
        .outbox
        .entries
        .iter()
        .filter(|entry| entry.waiting_preview.is_none())
        .peekable();
    bubbles.peek()?;
    let key = frame.reveal.key;
    let colors = crate::theme::colors(cx);
    let mut stack = v_flex()
        .w_full()
        .min_w_0()
        .flex_none()
        .mt(px(MessageKind::User.gap_after(chat.transcript.rows.last())))
        .gap(px(
            activity::Block::Message.gap_after(Some(activity::Block::Message))
        ))
        .text_size(type_size(15.))
        .text_color(rgb(colors.message))
        .line_height(type_size(27.));
    let mut preparing = false;
    for (index, entry) in bubbles.enumerate() {
        let token = entry.token;
        let bubble = Bubble {
            key,
            token,
            order: chat.transcript.items.len() + index,
            message: entry.body(),
            cards: &entry.cards,
            kind: Kind::User,
            flight: frame.flight.as_ref().filter(|f| f.token == token),
        };
        let bubble =
            w.with_element_namespace(("outgoing", key), |w| bubble.render(chat, deck, w, cx));
        stack = stack.child(h_flex().justify_end().child(bubble));
        if let Some(reason) = entry.failure() {
            stack = stack.child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .text_size(type_size(13.))
                    .text_color(rgb(colors.error))
                    .child(div().min_w_0().child(reason.to_owned()))
                    .child(
                        div()
                            .id(("retry-message", token))
                            .flex_none()
                            .cursor_pointer()
                            .text_color(rgb(colors.accent))
                            .child(tr("重新编辑", "Edit again"))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                cx.stop_propagation();
                                s.edit_failed(key, token, w, cx);
                                cx.notify();
                            })),
                    ),
            );
        } else {
            preparing = true;
        }
    }
    if preparing {
        stack = stack.child(progress(tr("正在准备…", "Preparing…"), &frame.clock, cx));
    }
    Some(stack)
}
