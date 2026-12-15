use super::*;
use alacritty_terminal::{
    grid::GridCell,
    term::{cell::Flags, point_to_viewport},
    vte::ansi::{Color, CursorShape},
};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Metrics {
    pub cols: u16,
    pub rows: u16,
    pub width: Pixels,
    pub height: Pixels,
    font_size: Pixels,
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            cols: 80,
            rows: 24,
            width: px(8.),
            height: px(18.),
            font_size: px(13.),
        }
    }
}

impl Metrics {
    pub fn new(area: Size<Pixels>, w: &Window, cx: &App) -> Self {
        let font_size = mono(cx, 13.).to_pixels(w.rem_size());
        let system = w.text_system();
        let id = system.resolve_font(&mono_font(cx));
        let width = system
            .ch_advance(id, font_size)
            .unwrap_or(font_size * 0.6)
            .max(px(1.));
        let height = (font_size * 1.4).ceil();
        let cols = (f32::from(area.width) / f32::from(width)) as u16;
        let rows = (f32::from(area.height) / f32::from(height)) as u16;
        Self {
            cols: cols.max(2),
            rows: rows.max(1),
            width,
            height,
            font_size,
        }
    }
}

impl Dimensions for Metrics {
    fn total_lines(&self) -> usize {
        self.rows.into()
    }
    fn screen_lines(&self) -> usize {
        self.rows.into()
    }
    fn columns(&self) -> usize {
        self.cols.into()
    }
}

impl Screen {
    pub(super) fn palette(&self, index: usize, cx: &App) -> u32 {
        if index < alacritty_terminal::term::color::COUNT
            && let Some(Rgb { r, g, b }) = self.term.colors()[index]
        {
            return u32::from_be_bytes([0, r, g, b]);
        }
        let colors = crate::theme::colors(cx);
        match index {
            0..=15 | 259..=266 => {
                let palette = if crate::theme::selected(cx) == crate::theme::Preset::Light {
                    [
                        0x212329, 0xa32331, 0x247139, 0x875800, 0x154ea4, 0x813490, 0x006879,
                        0x65666b, 0x707176, 0xca3532, 0x078437, 0xa06900, 0x2163c9, 0x9a45b4,
                        0x007e8a, 0xf3f3f3,
                    ]
                } else {
                    [
                        0x151519, 0xef747d, 0x97c990, 0xe7c577, 0x7ba6e4, 0xc796dc, 0x70c7c7,
                        0xd7d5d9, 0x85818b, 0xff9498, 0xb2e4a7, 0xffdf96, 0xa2caff, 0xe2aff5,
                        0x99eeee, 0xffffff,
                    ]
                };
                palette[if index >= 259 { index - 259 } else { index }]
            }
            16..=231 => {
                let n = index - 16;
                let level = |i: usize| [0, 95, 135, 175, 215, 255][i % 6];
                u32::from_be_bytes([0, level(n / 36), level(n / 6), level(n)])
            }
            232..=255 => (8 + (index as u32 - 232) * 10) * 0x010101,
            257 => colors.panel,
            258 => colors.accent,
            268 => colors.text_secondary,
            _ => colors.text,
        }
    }

    fn color(&self, color: Color, cx: &App) -> u32 {
        match color {
            Color::Spec(Rgb { r, g, b }) => u32::from_be_bytes([0, r, g, b]),
            Color::Named(n) => self.palette(n as usize, cx),
            Color::Indexed(i) => self.palette(i.into(), cx),
        }
    }

    pub(super) fn cursor_bounds(&self) -> Bounds<Pixels> {
        let m = self.metrics;
        let cursor = self.term.grid().cursor.point;
        Bounds::new(
            self.origin
                + point(
                    m.width * cursor.column.0 as f32,
                    m.height * cursor.line.0 as f32,
                ),
            size(m.width, m.height),
        )
    }

    pub(super) fn paint(&self, bounds: Bounds<Pixels>, w: &mut Window, cx: &mut App) {
        let m = self.metrics;
        let content = self.term.renderable_content();
        let colors = crate::theme::colors(cx);
        let active = self.focus.as_ref().is_some_and(|f| f.is_focused(w));
        let font = mono_font(cx);
        let mut text = String::new();
        let mut run = TextRun::default();
        let mut start = bounds.origin;
        let flush = |text: &mut String, run: &mut TextRun, start, w: &mut Window, cx: &mut App| {
            if text.is_empty() {
                return;
            }
            run.len = text.len();
            let line = w.text_system().shape_line(
                std::mem::take(text).into(),
                m.font_size,
                std::slice::from_ref(run),
                Some(m.width),
            );
            let _ = line.paint(start, m.height, TextAlign::Left, None, w, cx);
        };
        for cell in content.display_iter {
            let Some(pos) = point_to_viewport(content.display_offset, cell.point) else {
                continue;
            };
            let selected = content.selection.is_some_and(|s| s.contains(cell.point));
            let cursor = active
                && cell.point == content.cursor.point
                && content.cursor.shape != CursorShape::Hidden;
            if !selected && !cursor && cell.is_empty() && self.term.colors()[257].is_none() {
                flush(&mut text, &mut run, start, w, cx);
                continue;
            }
            let origin =
                bounds.origin + point(m.width * pos.column.0 as f32, m.height * pos.line as f32);
            let flags = cell.flags;
            let mut fg = self.color(cell.fg, cx);
            let mut bg = self.color(cell.bg, cx);
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if selected {
                bg = colors.active;
                fg = colors.text;
            }
            if cursor && content.cursor.shape == CursorShape::Block {
                bg = colors.accent;
                fg = colors.panel;
            }
            if bg != colors.panel {
                w.paint_quad(fill(Bounds::new(origin, size(m.width, m.height)), rgb(bg)));
            }
            let mut style = TextRun {
                font: font.clone(),
                color: if flags.contains(Flags::DIM) {
                    mix(bg, fg, 0.65)
                } else {
                    rgb(fg)
                }
                .into(),
                ..Default::default()
            };
            if flags.contains(Flags::BOLD) {
                style.font.weight = FontWeight::BOLD;
            }
            if flags.contains(Flags::ITALIC) {
                style.font.style = FontStyle::Italic;
            }
            if flags.intersects(Flags::ALL_UNDERLINES) {
                style.underline = Some(UnderlineStyle {
                    thickness: px(1.),
                    ..Default::default()
                });
            }
            if flags.contains(Flags::STRIKEOUT) {
                style.strikethrough = Some(StrikethroughStyle {
                    thickness: px(1.),
                    ..Default::default()
                });
            }
            let isolated = flags.intersects(Flags::WIDE_CHAR | Flags::WIDE_CHAR_SPACER)
                || cell.zerowidth().is_some();
            if isolated || pos.column.0 == 0 || style != run {
                flush(&mut text, &mut run, start, w, cx);
            }
            if text.is_empty() {
                start = origin;
                run = style;
            }
            if !flags.contains(Flags::WIDE_CHAR_SPACER) {
                if flags.contains(Flags::HIDDEN) || cell.c.is_control() {
                    text.push(' ');
                } else {
                    text.push(cell.c);
                    if let Some(marks) = cell.zerowidth() {
                        text.extend(marks);
                    }
                }
            }
            if isolated {
                flush(&mut text, &mut run, start, w, cx);
            }
            if cursor && content.cursor.shape != CursorShape::Block {
                let caret = if content.cursor.shape == CursorShape::Underline {
                    Bounds::new(
                        origin + point(px(0.), m.height - px(2.)),
                        size(m.width, px(2.)),
                    )
                } else {
                    Bounds::new(origin, size(px(2.), m.height))
                };
                w.paint_quad(fill(caret, rgb(colors.accent)));
            }
        }
        flush(&mut text, &mut run, start, w, cx);
        if active && !self.preedit.is_empty() {
            let mut text = self.preedit.replace(['\n', '\r'], " ");
            let mut run = TextRun {
                font,
                color: rgb(colors.accent).into(),
                ..Default::default()
            };
            flush(&mut text, &mut run, self.cursor_bounds().origin, w, cx);
        }
    }
}
