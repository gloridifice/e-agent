use super::*;
use alacritty_terminal::{
    index::{Column, Point as GridPoint, Side},
    selection::{Selection, SelectionType},
    term::viewport_to_point,
};
use std::ops::Range;

fn encode(stroke: &Keystroke, mode: TermMode) -> Option<String> {
    let m = stroke.modifiers;
    let key = stroke.key.as_str();
    let modifier = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.control);
    let sequence = |code: &str, suffix: &str, application: bool| {
        if modifier != 1 {
            format!(
                "\x1b[{};{modifier}{suffix}",
                if code.is_empty() { "1" } else { code }
            )
        } else if application {
            format!("\x1bO{suffix}")
        } else {
            format!("\x1b[{code}{suffix}")
        }
    };
    let cursor = |suffix| Some(sequence("", suffix, mode.contains(TermMode::APP_CURSOR)));
    let value = match key {
        "left" => return cursor("D"),
        "right" => return cursor("C"),
        "up" => return cursor("A"),
        "down" => return cursor("B"),
        "home" => return cursor("H"),
        "end" => return cursor("F"),
        "insert" => return Some(sequence("2", "~", false)),
        "delete" => return Some(sequence("3", "~", false)),
        "pageup" => return Some(sequence("5", "~", false)),
        "pagedown" => return Some(sequence("6", "~", false)),
        "f1" | "f2" | "f3" | "f4" => {
            return Some(sequence(
                "",
                ["P", "Q", "R", "S"][(key.as_bytes()[1] - b'1') as usize],
                true,
            ));
        }
        "f5" | "f6" | "f7" | "f8" | "f9" | "f10" | "f11" | "f12" => {
            let index = key[1..].parse::<usize>().ok()? - 5;
            return Some(sequence(
                ["15", "17", "18", "19", "20", "21", "23", "24"][index],
                "~",
                false,
            ));
        }
        "escape" => "\x1b",
        "enter" => "\r",
        "tab" if m.shift => "\x1b[Z",
        "tab" => "\t",
        "backspace" if m.control => "\x08",
        "backspace" => "\x7f",
        "space" if m.control => "\0",
        "space" => " ",
        _ if m.control && key.len() == 1 => {
            let ch = match key.as_bytes()[0].to_ascii_uppercase() {
                b'@'..=b'_' => key.as_bytes()[0] & 31,
                b'2' => 0,
                b'3'..=b'7' => key.as_bytes()[0] - b'3' + 27,
                b'8' | b'?' => 127,
                b'/' | b'-' => 31,
                _ => return None,
            };
            return Some(format!("{}{}", if m.alt { "\x1b" } else { "" }, ch as char));
        }
        _ if m.alt && key.chars().count() == 1 => stroke.key_char.as_deref().unwrap_or(key),
        _ => return None, // Printable text, including IME commits, belongs to the input handler.
    };
    Some(if m.alt {
        format!("\x1b{value}")
    } else {
        value.into()
    })
}

impl Screen {
    fn input(&mut self, text: String, cx: &mut Context<Self>) {
        self.term.selection = None;
        self.term.scroll_display(Scroll::Bottom);
        self.write(text.into_bytes());
        cx.notify();
    }

    pub(super) fn key(&mut self, event: &KeystrokeEvent, cx: &mut Context<Self>) -> bool {
        let stroke = &event.keystroke;
        let m = stroke.modifiers;
        if !self.preedit.is_empty() || event.input_preference == InputPreference::CharacterInput {
            return false;
        }
        #[cfg(target_os = "macos")]
        if m.platform {
            if m.control || m.alt || m.shift {
                return false;
            }
            match stroke.key.as_str() {
                "c" => {
                    self.copy_selection(cx);
                }
                "v" => self.paste(cx),
                _ => return false,
            }
            return true;
        }
        #[cfg(target_os = "macos")]
        if m.alt
            && !m.control
            && stroke
                .key_char
                .as_ref()
                .is_some_and(|s| s.is_empty() || !s.is_ascii())
        {
            // Let AppKit compose Option characters and dead keys.
            return false;
        }
        #[cfg(not(target_os = "macos"))]
        if m.control && !m.alt && !m.platform {
            if stroke.key == "c" {
                if self.copy_selection(cx) || m.shift {
                    return true;
                }
            } else if stroke.key == "v" {
                self.paste(cx);
                return true;
            }
        }
        if let Some(text) = encode(stroke, *self.term.mode()) {
            self.input(text, cx);
            true
        } else {
            false
        }
    }

    pub(super) fn copy_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(text) = self.term.selection_to_string().filter(|s| !s.is_empty()) else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.term.selection = None;
        cx.notify();
        true
    }

    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(item) = cx.read_from_clipboard() {
            self.paste_item(item, cx);
        }
    }

    fn paste_item(&mut self, item: ClipboardItem, cx: &mut Context<Self>) {
        if self.preedit.is_empty()
            && let Some(text) = item.text()
        {
            let text = if self.term.mode().contains(TermMode::BRACKETED_PASTE) {
                format!(
                    "\x1b[200~{}\x1b[201~",
                    text.replace(|ch: char| matches!(ch, '\x1b' | '\u{80}'..='\u{9f}'), "")
                )
            } else {
                text.replace("\r\n", "\r").replace('\n', "\r")
            };
            self.input(text, cx);
        }
    }

    pub(super) fn clear_preedit(&mut self) {
        self.preedit.clear();
        self.preedit_selection = 0..0;
    }

    fn cell(&self, position: Point<Pixels>) -> (GridPoint<usize>, Side) {
        let p = position - self.origin;
        let x = f32::from(p.x) / f32::from(self.metrics.width);
        let y = f32::from(p.y) / f32::from(self.metrics.height);
        let col = (x as usize).min(self.term.columns() - 1);
        let line = (y as usize).min(self.term.screen_lines() - 1);
        (
            GridPoint::new(line, Column(col)),
            if x - (col as f32) < 0.5 {
                Side::Left
            } else {
                Side::Right
            },
        )
    }

    fn mouse_report(&mut self, p: Point<Pixels>, code: u8, release: bool) {
        let (pos, _) = self.cell(p);
        let (x, y) = (pos.column.0 + 1, pos.line + 1);
        if self.term.mode().contains(TermMode::SGR_MOUSE) {
            self.write(
                format!("\x1b[<{code};{x};{y}{}", if release { 'm' } else { 'M' }).into_bytes(),
            );
        } else if x <= 223 && y <= 223 {
            self.write(vec![
                27,
                b'[',
                b'M',
                32 + if release { 3 } else { code },
                32 + x as u8,
                32 + y as u8,
            ]);
        }
    }

    pub(super) fn mouse_down(
        &mut self,
        e: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !e.modifiers.shift && self.term.mode().intersects(TermMode::MOUSE_MODE) {
            self.reporting_click = true;
            self.mouse_report(
                e.position,
                if e.button == MouseButton::Right { 2 } else { 0 },
                false,
            );
            cx.stop_propagation();
        } else if e.button == MouseButton::Left {
            self.selecting = true;
            let (pos, side) = self.cell(e.position);
            let ty = match e.click_count {
                2 => SelectionType::Semantic,
                3 => SelectionType::Lines,
                _ => SelectionType::Simple,
            };
            self.term.selection = Some(Selection::new(
                ty,
                viewport_to_point(self.term.grid().display_offset(), pos),
                side,
            ));
        }
        cx.notify();
    }

    pub(super) fn mouse_move(
        &mut self,
        e: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selecting && e.pressed_button == Some(MouseButton::Left) {
            let (pos, side) = self.cell(e.position);
            let pos = viewport_to_point(self.term.grid().display_offset(), pos);
            if let Some(selection) = &mut self.term.selection {
                selection.update(pos, side);
                cx.notify();
            }
        } else if !e.modifiers.shift
            && self
                .term
                .mode()
                .intersects(TermMode::MOUSE_MOTION | TermMode::MOUSE_DRAG)
        {
            if e.pressed_button == Some(MouseButton::Left) {
                self.mouse_report(e.position, 32, false);
            } else if self.term.mode().contains(TermMode::MOUSE_MOTION) {
                self.mouse_report(e.position, 35, false);
            }
        }
    }

    pub(super) fn mouse_up(&mut self, e: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        if std::mem::take(&mut self.reporting_click) {
            self.mouse_report(
                e.position,
                if e.button == MouseButton::Right { 2 } else { 0 },
                true,
            );
        }
        self.selecting = false;
    }

    pub(super) fn wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.modifiers.control {
            return;
        }
        let lines = match e.delta {
            ScrollDelta::Lines(p) => p.y,
            ScrollDelta::Pixels(p) => f32::from(p.y) / f32::from(self.metrics.height),
        };
        let mode = *self.term.mode();
        let count = lines.abs().ceil().min(100.) as usize;
        if !e.modifiers.shift && mode.intersects(TermMode::MOUSE_MODE) {
            for _ in 0..count {
                self.mouse_report(e.position, if lines > 0. { 64 } else { 65 }, false);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            self.write(
                if lines > 0. { "\x1bOA" } else { "\x1bOB" }
                    .repeat(count)
                    .into_bytes(),
            );
        } else {
            self.term
                .scroll_display(Scroll::Delta(count as i32 * lines.signum() as i32));
        }
        cx.notify();
    }
}

impl EntityInputHandler for Screen {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let utf16: Vec<_> = self.preedit.encode_utf16().collect();
        let range = range.start..range.end.min(utf16.len());
        let text = String::from_utf16(utf16.get(range.clone())?).ok()?;
        *adjusted = Some(range);
        Some(text)
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.preedit_selection.clone(),
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.preedit.is_empty()).then(|| 0..self.preedit.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.clear_preedit();
        cx.notify();
    }
    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        self.paste_item(item, cx);
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_preedit();
        if text.is_empty() {
            cx.notify();
        } else {
            self.input(text.into(), cx);
        }
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preedit = text.into();
        let end = text.encode_utf16().count();
        self.preedit_selection = selection
            .filter(|range| range.end <= end)
            .unwrap_or(end..end);
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(self.cursor_bounds())
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
