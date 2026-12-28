use super::*;
use crate::content::links::documents::Document;
use e_native_ui::components::tooltip;
use unicode_segmentation::UnicodeSegmentation;

fn fit_filename(label: &SharedString, width: Pixels, w: &Window) -> ShapedLine {
    let style = w.text_style();
    let size = type_size(14.).to_pixels(w.rem_size());
    let shape = |text: SharedString| {
        let run = style.to_run(text.len());
        w.text_system().shape_line(text, size, &[run], None)
    };
    let full = shape(label.clone());
    if full.width() <= width {
        return full;
    }

    let mut cuts: Vec<_> = label.grapheme_indices(true).map(|(i, _)| i).collect();
    cuts.push(label.len());
    let count = cuts.len() - 1;
    let extension = label
        .rfind('.')
        .filter(|&i| i > 0)
        .and_then(|dot| cuts.binary_search(&dot).ok())
        .map_or(0, |i| count - i);
    let (mut low, mut high) = (0, count);
    let mut best = shape("…".into());
    while low + 1 < high {
        let keep = (low + high) / 2;
        // Keep the extension first, then split the stem between both ends.
        let head = keep.saturating_sub(extension).div_ceil(2);
        let left = label[..cuts[head]].trim_end_matches(['-', '.']);
        let mut start = count - (keep - head);
        if start < count - extension && matches!(&label[cuts[start]..cuts[start + 1]], "-" | ".") {
            start += 1;
        }
        let right = &label[cuts[start]..];
        let candidate = shape(format!("{left}…{right}").into());
        if candidate.width() <= width {
            low = keep;
            best = candidate;
        } else {
            high = keep;
        }
    }
    best
}

// Measure in the final flex slot, after the two actions have taken their space.
fn filename(label: String) -> impl IntoElement {
    let label: SharedString = label.replace(['\n', '\r', '\t'], " ").into();
    canvas(
        |_, _, _| (),
        move |bounds, _, w, cx| {
            if !bounds.intersects(&w.content_mask().bounds) {
                return;
            }
            let line = fit_filename(&label, bounds.size.width, w);
            let _ = line.paint(
                bounds.origin,
                bounds.size.height,
                TextAlign::Left,
                None,
                w,
                cx,
            );
        },
    )
    .w_full()
    .h(type_size(20.))
}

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
        let show_in_folder = tr("在文件管理器中显示", "Show in file manager");
        let card = Card {
            id: offset as u64,
            path: file.path.clone(),
            file: Some(file.clone()),
        };
        let mut target = peek::Target::new(&card, None, w);
        target.document = Some(document.clone());
        let previewable = target.previewable();
        let view_image = file.image && previewable;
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
        let rise = if file.image {
            0.
        } else if matches!(sheet, Sheet::Archive) {
            5.
        } else {
            11.
        };
        let art = div().absolute();
        let art = if file.image {
            art.left(unit * 7.)
                .top(unit * 10.)
                .w(unit * 40.)
                .h(unit * 36.)
                .child(CardArt::delivered_photo(
                    &document,
                    offset,
                    thumbnails && previewable,
                    -8,
                    w,
                    cx,
                ))
        } else if matches!(sheet, Sheet::Archive) {
            art.left(unit * 9.)
                .top(-unit * rise)
                .w(unit * 54.)
                .h(unit * 48.)
                .children(CardArt::delivered_file(sheet, w, cx))
        } else {
            let ext = file
                .path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("FILE")
                .to_ascii_uppercase();
            art.left(unit * 9.)
                .top(-unit * rise)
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
        let delivery = document.clone();
        let locate_file = move |event: &ClickEvent, _: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            if event.click_count() == 1 {
                let _ = folder.update(cx, |s, cx| {
                    if s.attachment_peek.dismiss() {
                        cx.notify();
                    }
                    reveal(delivery.clone(), cx);
                });
            }
        };
        let open_menu = move |_: &MouseDownEvent, w: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            let _ = context.update(cx, |s, cx| s.attachment_context(&target_menu, w, cx));
        };
        // The raised edge lies outside the body hitbox. Keep the surrounding gap inert.
        let art = art.when(rise > 0., |art| {
            art.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(unit * rise)
                    .id(("document-edge", offset))
                    .cursor_pointer()
                    .tooltip(tooltip(format!("{}\n{show_in_folder}", name(file))))
                    .on_click(locate_file.clone())
                    .on_mouse_down(MouseButton::Right, open_menu.clone())
                    .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation()),
            )
        });
        let open = row()
            .relative()
            .id(("document-open", offset))
            .flex_1()
            .min_w_0()
            .items_start()
            .min_h(unit * 56.)
            .pl(unit * if file.image { 54. } else { 70. })
            .pr(unit * 6.)
            .py(unit * 9.)
            .gap(unit * 8.)
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(if view_image {
                name(file)
            } else {
                format!("{show_in_folder}: {}", name(file))
            })
            .when(!previewable, |open| {
                open.tooltip(tooltip(format!("{}\n{show_in_folder}", name(file))))
            })
            .when(view_image, |open| {
                open.on_click(move |event, w, cx| {
                    cx.stop_propagation();
                    if event.click_count() != 1 {
                        return;
                    }
                    let _ = click.update(cx, |_, cx| {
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
                    });
                })
            })
            .child(art)
            .child(
                column()
                    .min_w_0()
                    .flex_1()
                    .gap(unit * 2.)
                    .child(
                        div()
                            .overflow_hidden()
                            .font_weight(FontWeight::MEDIUM)
                            .child(filename(name(file))),
                    )
                    .child(
                        div()
                            .truncate()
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
            show_in_folder,
        )
        .on_click(locate_file.clone());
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
            .justify_end()
            .pt(unit * (7. + rise))
            .pb(unit * 6.)
            .child(
                bot_art::card(cx)
                    .id(("document", offset))
                    .when(!view_image, |card| {
                        card.cursor_pointer().on_click(locate_file)
                    })
                    .flex()
                    .items_start()
                    .flex_none()
                    .w_full()
                    .pr(unit * 8.)
                    .hover(move |style| style.bg(rgb(colors.hover)))
                    .on_prepaint(move |mut bounds, w, _| {
                        bounds.origin.y -= unit * rise;
                        bounds.size.height += unit * rise;
                        anchor.measure_document(bounds, w);
                    })
                    .on_hover(move |over, w, cx| {
                        let _ =
                            pointer.update(cx, |s, cx| s.hover_attachment(&hover, *over, w, cx));
                    })
                    .on_mouse_down(MouseButton::Right, open_menu)
                    .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(open)
                    .child(
                        row()
                            .flex_none()
                            .h(unit * 34.)
                            .gap(unit * 2.)
                            .child(locate)
                            .child(more),
                    ),
            )
            .into_any_element()
    }
}
