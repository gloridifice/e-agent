use super::*;
use crate::content::links::documents::Document;
use e_native_ui::components::tooltip;

pub(in crate::ui) fn status_file(
    i: usize,
    document: &Document,
    w: &mut Window,
    cx: &mut Cx,
) -> impl IntoElement + use<> {
    let file = &document.file;
    let c = crate::theme::colors(cx);
    let label = name(file);
    let action = tr("打开文件所在位置", "Show in file manager");
    let (over, change) = effects::hover_state(&("bot-file-hover", i).into(), w);
    let open = document.clone();
    row()
        .id(("bot-file", i))
        .flex_none()
        .w_full()
        .min_w_0()
        .py(px(6.))
        .px(px(9.))
        .gap(px(9.))
        .rounded(px(crate::theme::radius(cx).md.into()))
        .cursor_pointer()
        .role(Role::Button)
        .aria_label(format!("{action}: {label}"))
        .tooltip(tooltip(format!("{action}\n{}", file.path.display())))
        .text_color(mix(c.text_secondary, c.text, 0.42))
        .hover(move |s| {
            s.bg(rgb(c.hover).opacity(NAV_HOVER))
                .text_color(rgb(c.text))
        })
        .child(
            div()
                .relative()
                .flex_none()
                .w(px(16.))
                .h(px(20.))
                .opacity(if over { 1. } else { 0.58 })
                .children(CardArt::delivered_file(Sheet::for_path(&file.path), w, cx)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(type_size(13.))
                .child(label),
        )
        .when(over, |row| {
            row.child(
                div()
                    .flex_none()
                    .text_color(rgb(c.text_secondary))
                    .text_size(type_size(11.))
                    .child(file_summary(file)),
            )
        })
        .on_hover(change)
        .on_click(click(cx, move |_, _, cx| reveal(open.clone(), cx)))
}

pub(super) fn reveal(document: Document, cx: &mut Cx) {
    cx.spawn(async move |view, cx| {
        let path = cx.background_spawn(async move { document.recheck() }).await;
        let _ = view.update(cx, |s, cx| {
            if let Some(path) = path {
                cx.reveal_path(&path);
            } else {
                s.local_error(tr("附件不可用", "Attachment unavailable"));
                cx.notify();
            }
        });
    })
    .detach();
}

impl Deck {
    pub(crate) fn document(
        document: Document,
        offset: usize,
        thumbnails: bool,
        desktop: WeakEntity<Desktop>,
        w: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let file = &document.file;
        let open_file = document.clone();
        let folder = desktop.clone();
        let card = Card {
            id: offset as u64,
            path: file.path.clone(),
            file: Some(file.clone()),
        };
        let mut target = peek::Target::new(&card, None, w);
        target.document = Some(document.clone());
        let previewable = target.previewable();
        let hover = target.clone();
        let anchor = target.clone();
        let menu = target.clone();
        let target_menu = target.clone();
        let pointer = desktop.clone();
        let click = desktop.clone();
        let context = desktop.clone();
        let colors = crate::theme::colors(cx);
        let unit = w.rem_size() / 16.;
        let sheet = Sheet::for_path(&file.path);
        let art = div().absolute().left(unit * 9.);
        let art = if file.image || matches!(sheet, Sheet::Archive) {
            let frame = art.top(-unit * 5.).w(unit * 54.).h(unit * 48.);
            if !file.image {
                frame.children(CardArt::delivered_file(sheet, w, cx))
            } else {
                frame.child(CardArt::delivered_photo(
                    &document,
                    offset,
                    thumbnails && previewable,
                    -8,
                    w,
                    cx,
                ))
            }
        } else {
            let ext = file
                .path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("FILE")
                .to_ascii_uppercase();
            art.top(-unit * 11.)
                .w(unit * 48.)
                .h(unit * 57.)
                .children(CardArt::delivered_file(sheet, w, cx))
                .child(
                    row()
                        .size_full()
                        .justify_center()
                        .pt(unit * 8.)
                        .text_size(type_size(13.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0x354968))
                        .child(div().max_w(unit * 44.).truncate().child(ext)),
                )
        };
        let open = row()
            .relative()
            .id(("document-open", offset))
            .flex_1()
            .min_w_0()
            .items_start()
            .min_h(unit * 56.)
            .pl(unit * 70.)
            .pr(unit * 6.)
            .py(unit * 9.)
            .gap(unit * 8.)
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(name(file))
            .on_click(move |event, w, cx| {
                cx.stop_propagation();
                if event.click_count() != 1 {
                    return;
                }
                let _ = click.update(cx, |s, cx| {
                    if !previewable {
                        reveal(open_file.clone(), cx);
                    } else if open_file.file.image {
                        let doc = open_file.clone();
                        cx.spawn_in(w, async move |view, cx| {
                            let result = cx.background_spawn(async move { doc.read() }).await;
                            let _ = view.update_in(cx, |s, w, cx| {
                                if let Some(file) = result {
                                    s.open_attachment(file, w, cx);
                                } else {
                                    s.local_error(tr("附件不可用", "Attachment unavailable"));
                                    cx.notify();
                                }
                            });
                        })
                        .detach();
                    } else {
                        s.show_attachment(&target, w, cx);
                    }
                });
            })
            .child(art)
            .child(
                column()
                    .min_w_0()
                    .flex_1()
                    .gap(unit * 2.)
                    .child(
                        div()
                            .text_size(type_size(14.))
                            .line_height(type_size(20.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(name(file)),
                    )
                    .child(
                        div()
                            .text_size(type_size(12.))
                            .line_height(type_size(16.))
                            .text_color(rgb(colors.text_secondary))
                            .child(file_summary(file)),
                    ),
            );
        let locate = tool(
            w,
            cx,
            ("document-reveal", offset),
            Glyph::FolderOpen,
            tr("在文件管理器中显示", "Show in file manager"),
        )
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let _ = folder.update(cx, |_, cx| reveal(document.clone(), cx));
        });
        let more = tool(
            w,
            cx,
            ("document-more", offset),
            Glyph::Ellipsis,
            tr("更多操作", "More actions"),
        )
        .on_click(move |_, w, cx| {
            cx.stop_propagation();
            let _ = desktop.update(cx, |s, cx| s.attachment_context(&menu, w, cx));
        });
        column()
            .w(unit * 308.)
            .max_w_full()
            .min_w_0()
            .flex_none()
            .pt(unit * 20.)
            .pb(unit * 6.)
            .child(
                bot_art::card(cx)
                    .id(("document", offset))
                    .flex()
                    .items_start()
                    .flex_grow(1.)
                    .w_full()
                    .pr(unit * 8.)
                    .hover(move |style| style.bg(rgb(colors.hover)))
                    .on_prepaint(move |bounds, w, _| anchor.measure_document(bounds, w))
                    .on_hover(move |over, w, cx| {
                        let _ =
                            pointer.update(cx, |s, cx| s.hover_attachment(&hover, *over, w, cx));
                    })
                    .on_mouse_down(MouseButton::Right, move |_, w, cx| {
                        cx.stop_propagation();
                        let _ =
                            context.update(cx, |s, cx| s.attachment_context(&target_menu, w, cx));
                    })
                    .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(open)
                    .child(row().mt(unit * 5.).gap(unit * 2.).child(locate).child(more)),
            )
            .into_any_element()
    }
}
