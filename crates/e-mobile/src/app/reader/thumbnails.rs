use super::*;
use e_runtime::remote_resources::Occurrence;
use std::{collections::VecDeque, sync::Arc};
use yummy_gpui::kit::base::ElementExt;

#[derive(Default)]
pub(super) struct Thumbnails {
    pending: Option<Source>,
    entries: VecDeque<(Source, Option<Arc<Image>>)>,
}

impl Thumbnails {
    pub fn retain(&mut self, index: &Index) {
        self.entries
            .retain(|(source, _)| index.current(*source).is_some());
    }

    pub fn receive(&mut self, index: &Index, source: Source, bytes: Option<Vec<u8>>) {
        if self.pending != Some(source) {
            return;
        }
        self.pending = None;
        if index.current(source).is_none() {
            return;
        }
        let image = bytes.map(|b| Arc::new(Image::from_bytes(ImageFormat::Png, b)));
        self.entries.push_front((source, image));
        self.entries.truncate(48);
    }
}

impl Mobile {
    pub(super) fn thumbnail(
        &self,
        at: usize,
        occurrence: Occurrence,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let r = &self.reader;
        let source = r.index.source(at);
        let c = theme::colors(cx);
        let tile = target(("image", r.index.token(at)), "Open image", cx)
            .relative()
            .size(px(96.))
            .justify_center()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(rgb(c.surface))
            .on_click(cx.listener(move |this, _, w, cx| {
                dismiss(w, cx);
                this.op(
                    Op::Resource(source, occurrence.clone(), ResourceKind::ImagePng),
                    cx,
                );
            }));
        match r.thumbnails.entries.iter().find(|(key, _)| *key == source) {
            Some((_, Some(image))) => tile.child(
                img(image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            ),
            Some((_, None)) => tile.child(glyph(Glyph::Image, 22.)),
            None => {
                let this = cx.weak_entity();
                tile.child(glyph(Glyph::Hourglass, 17.)).when(
                    r.thumbnails.pending.is_none(),
                    |tile| {
                        tile.on_prepaint(move |bounds, w, cx| {
                            if bounds.intersects(&w.content_mask().bounds) {
                                w.defer(cx, move |_, cx| {
                                    let _ = this
                                        .update(cx, |this, _| this.reader.load_thumbnail(source));
                                });
                            }
                        })
                    },
                )
            }
        }
    }
}

impl Reader {
    fn load_thumbnail(&mut self, source: Source) {
        if self.thumbnails.pending.is_none()
            && let Some(at) = self.index.current(source)
            && let Some(occurrence) = self.items[at].remote_image()
            && let Some(tx) = &self.ops
            && tx
                .try_send(Op::Resource(
                    source,
                    occurrence.clone(),
                    ResourceKind::ThumbnailPng,
                ))
                .is_ok()
        {
            self.thumbnails.pending = Some(source);
        }
    }
}
