use std::ops::Range;
use vte::{Params, Perform};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Attributes {
    pub foreground: bool,
    pub bold: bool,
    pub italic: bool,
}

#[derive(Default)]
pub struct Display {
    pub text: String,
    pub runs: Vec<(Range<usize>, Attributes)>,
}

#[derive(Default)]
struct Output {
    display: Display,
    attrs: Attributes,
    start: usize,
}

impl Output {
    fn flush(&mut self) {
        let end = self.display.text.len();
        if end > self.start {
            self.display.runs.push((self.start..end, self.attrs));
            self.start = end;
        }
    }
}

impl Perform for Output {
    fn print(&mut self, c: char) {
        if !c.is_control() {
            self.display.text.push(c);
        }
    }
    fn execute(&mut self, byte: u8) {
        if byte == b'\n' {
            self.display.text.push('\n');
        }
    }
    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        if action != 'm' || !intermediates.is_empty() || ignore {
            return;
        }
        self.flush();
        let mut groups = params.iter();
        while let Some(group) = groups.next() {
            match group[0] {
                0 => self.attrs = Attributes::default(),
                1 => self.attrs.bold = true,
                3 => self.attrs.italic = true,
                22 => self.attrs.bold = false,
                23 => self.attrs.italic = false,
                30..=37 | 90..=97 => self.attrs.foreground = true,
                39 => self.attrs.foreground = false,
                channel @ (38 | 48 | 58) => {
                    // Colon components form a single group; semicolon components do not.
                    if group.len() == 1 {
                        let count = match groups.next() {
                            Some([5]) => 1,
                            Some([2]) => 3,
                            _ => break,
                        };
                        if groups.by_ref().take(count).count() != count {
                            break;
                        }
                    } else if !matches!(group, [_, 5, _] | [_, 2, _, _, _] | [_, 2, _, _, _, _]) {
                        continue;
                    }
                    if channel == 38 {
                        self.attrs.foreground = true;
                    }
                }
                _ => {}
            }
        }
    }
}

pub fn display(raw: &str, tabs: &str) -> Display {
    let mut normalized = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                normalized.push('\n');
            }
            '\t' => normalized.push_str(tabs),
            '\u{90}' | '\u{98}' | '\u{9b}'..='\u{9f}' => {
                normalized.push('\x1b');
                normalized.push((c as u8 - 0x40) as char);
            }
            _ => normalized.push(c),
        }
    }
    let mut output = Output::default();
    vte::Parser::new().advance(&mut output, normalized.as_bytes());
    output.flush();
    output.display
}

#[test]
fn extended_background_components_are_not_sgr_commands() {
    let out = display("\x1b[48;2;31;1;3m中\x1b[38:2::0:0:0mx\x1b[39m尾", "");
    assert_eq!(out.text, "中x尾");
    assert_eq!(
        out.runs,
        [
            (0..3, Attributes::default()),
            (
                3..4,
                Attributes {
                    foreground: true,
                    ..Default::default()
                }
            ),
            (4..7, Attributes::default())
        ]
    );
}
