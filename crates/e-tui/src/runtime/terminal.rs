//! Single-owner terminal lifecycle and atomic frame submission.

use std::{
    io::{self, BufWriter, Stdout, Write},
    time::{Duration, Instant},
};

use crossterm::{
    cursor,
    event::{DisableFocusChange, DisableMouseCapture, EnableFocusChange, EnableMouseCapture},
    execute,
    terminal::{
        disable_raw_mode, enable_raw_mode, BeginSynchronizedUpdate, EndSynchronizedUpdate,
        EnterAlternateScreen, LeaveAlternateScreen,
    },
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Position, Size},
    Frame, Terminal,
};

use crate::profile::{CountingBackend, CountingWriter, IoCounters, IoSnapshot};

const WRITER_CAPACITY: usize = 64 * 1024;

pub const MAX_IMAGE_SOURCE_BYTES: usize = crate::math_graphics::MAX_SOURCE_BYTES;
pub type TranscriptImageLoader = fn(workspace: &str, path: &str, markdown: bool) -> Option<Vec<u8>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphicsProtocol {
    Kitty,
    Sixel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphicsCapability {
    pub protocol: GraphicsProtocol,
    pub cell_width: u16,
    pub cell_height: u16,
}

pub type TerminalWriter = CountingWriter<BufWriter<Stdout>>;
pub type TerminalBackend = CountingBackend<CrosstermBackend<TerminalWriter>>;

#[derive(Debug, Clone, Copy, Default)]
pub struct FrameTransaction {
    pub render: Duration,
    pub total: Duration,
    pub io: IoSnapshot,
}

fn begin_sync<W: Write>(writer: &mut W, enabled: bool) -> io::Result<()> {
    if enabled {
        execute!(writer, BeginSynchronizedUpdate)?;
    }
    Ok(())
}

fn leave_terminal_modes<W: Write>(writer: &mut W) -> io::Result<()> {
    execute!(
        writer,
        LeaveAlternateScreen,
        cursor::Show,
        DisableMouseCapture,
        DisableFocusChange,
        crossterm::event::DisableBracketedPaste
    )
}

/// Always attempts the synchronized-output terminator. `first` wins over an
/// End/flush error so callers see the operation that originally failed.
fn finish_sync<W: Write, T>(writer: &mut W, enabled: bool, first: io::Result<T>) -> io::Result<T> {
    let end = if enabled {
        execute!(writer, EndSynchronizedUpdate)
    } else {
        writer.flush()
    };
    match (first, end) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Ok(value), Ok(())) => Ok(value),
    }
}

fn remember_success(restored: &mut bool, result: io::Result<()>) -> io::Result<()> {
    if result.is_ok() {
        *restored = true;
    }
    result
}

/// Owns every terminal state transition. `restore` is idempotent and Drop is
/// a final safety net for early returns from the async runtime.
pub struct TerminalOwner {
    terminal: Terminal<TerminalBackend>,
    counters: IoCounters,
    sync_output: bool,
    restored: bool,
    #[cfg(unix)]
    keyboard_flags_pushed: bool,
    graphics_probed: bool,
    graphics: Option<crate::math_graphics::TerminalGraphics>,
    #[cfg(windows)]
    cell_pixels: Option<tokio::sync::watch::Receiver<ratatui_image::FontSize>>,
}

impl TerminalOwner {
    pub fn new() -> io::Result<Self> {
        Self::new_with_input_setup(|| Ok(()))
    }

    pub fn new_with_input_setup(setup_input: impl FnOnce() -> io::Result<()>) -> io::Result<Self> {
        Self::new_with_options(setup_input, true)
    }

    pub fn new_with_options(
        setup_input: impl FnOnce() -> io::Result<()>,
        sync_output: bool,
    ) -> io::Result<Self> {
        enable_raw_mode()?;
        let counters = IoCounters::default();
        let writer = CountingWriter::new(
            BufWriter::with_capacity(WRITER_CAPACITY, std::io::stdout()),
            counters.clone(),
        );
        let crossterm = CrosstermBackend::new(writer);
        let mut backend = CountingBackend::new(crossterm, counters.clone());
        if let Err(error) = execute!(
            backend,
            crossterm::event::EnableBracketedPaste,
            EnableMouseCapture,
            EnableFocusChange,
            EnterAlternateScreen,
            cursor::Hide
        ) {
            // `execute!` may have delivered a prefix of the setup commands
            // before its write/flush failed. Drop the failed buffer first (its
            // Drop may retry residual bytes), then recover through a fresh
            // handle so no late setup write can undo the rollback.
            drop(backend);
            let mut stdout = std::io::stdout();
            let _ = leave_terminal_modes(&mut stdout);
            let _ = disable_raw_mode();
            return Err(error);
        }
        let terminal = match Terminal::new(backend) {
            Ok(terminal) => terminal,
            Err(error) => {
                // Terminal construction failed after entering the alternate
                // screen. Use a fresh stdout handle for best-effort recovery.
                let mut stdout = std::io::stdout();
                let _ = leave_terminal_modes(&mut stdout);
                let _ = disable_raw_mode();
                return Err(error);
            }
        };
        // Ratatui/crossterm terminal construction leaves the Windows input
        // mode at its raw-mode flags. Enable VT input only after construction;
        // doing it immediately after `enable_raw_mode` is too early and the
        // later setup silently clears 0x0200, so Esc/navigation never enter
        // the byte stream even though ordinary characters still do.
        if let Err(error) = setup_input() {
            drop(terminal);
            let mut stdout = std::io::stdout();
            let _ = leave_terminal_modes(&mut stdout);
            let _ = disable_raw_mode();
            return Err(error);
        }
        #[cfg(unix)]
        let keyboard_flags_pushed = {
            use crossterm::event::{KeyboardEnhancementFlags, PushKeyboardEnhancementFlags};
            use std::io::IsTerminal;

            // Unsupported terminals ignore this request. A capability query would
            // compete with the startup input owner for keys and device replies.
            io::stdin().is_terminal()
                && io::stdout().is_terminal()
                && execute!(
                    io::stdout(),
                    PushKeyboardEnhancementFlags(
                        KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    )
                )
                .is_ok()
        };
        Ok(Self {
            terminal,
            counters,
            sync_output,
            restored: false,
            #[cfg(unix)]
            keyboard_flags_pushed,
            graphics_probed: false,
            graphics: None,
            #[cfg(windows)]
            cell_pixels: None,
        })
    }

    pub async fn negotiate_graphics(
        &mut self,
        input: &mut crate::runtime::ProductionTerminalEvents,
        diagnostic: bool,
    ) {
        if std::mem::replace(&mut self.graphics_probed, true) {
            return;
        }
        let evidence = input.probe_graphics().await;
        let selected = evidence.and_then(|p| p.selected());
        if diagnostic {
            eprintln!(
                "[e timing] terminal graphics: {evidence:?}; selected: {:?}",
                selected.map(|(protocol, _, _)| protocol)
            );
        }
        if let Some((protocol, font, default_bg)) = selected {
            self.graphics = Some(crate::math_graphics::TerminalGraphics::new(
                protocol, font, default_bg,
            ));
            #[cfg(windows)]
            {
                self.cell_pixels = Some(input.watch_cell_pixels(font));
            }
        }
    }

    pub fn graphics_capability(&self) -> Option<GraphicsCapability> {
        use ratatui_image::picker::ProtocolType;
        let (protocol, font) = self.graphics.as_ref()?.metrics();
        Some(GraphicsCapability {
            protocol: match protocol {
                ProtocolType::Kitty => GraphicsProtocol::Kitty,
                ProtocolType::Sixel => GraphicsProtocol::Sixel,
                _ => return None,
            },
            cell_width: font.width,
            cell_height: font.height,
        })
    }

    pub fn enable_transcript_images(&mut self, loader: TranscriptImageLoader) {
        if let Some(graphics) = &mut self.graphics {
            graphics.enable_pictures(loader);
        }
    }

    pub fn images_deferred(&self) -> bool {
        self.graphics
            .as_ref()
            .is_some_and(|graphics| graphics.pictures_deferred)
    }

    pub fn set_herdr_fallback_cell_aspect(&mut self, aspect: Option<f64>) -> bool {
        self.graphics.as_mut().is_some_and(|graphics| {
            graphics.set_herdr_fallback_cell_aspect(
                aspect.filter(|&aspect| crate::config::valid_herdr_fallback_cell_aspect(aspect)),
            )
        })
    }

    #[cfg(unix)]
    pub fn refresh_graphics_cell_pixels(&mut self, columns: u16, rows: u16) {
        if let Some(graphics) = &mut self.graphics {
            if let Some(font) = super::input::graphics::window_cell_font(Some((columns, rows))) {
                graphics.set_font(font);
            }
        }
    }

    pub async fn wait_for_graphics_change(&mut self) {
        let Some(graphics) = &mut self.graphics else {
            return std::future::pending().await;
        };
        #[cfg(windows)]
        if let Some(pixels) = &mut self.cell_pixels {
            loop {
                tokio::select! {
                    _ = graphics.picture_completed() => return,
                    change = pixels.changed() => {
                        if change.is_err() {
                            break;
                        }
                        if graphics.set_font(*pixels.borrow_and_update()) {
                            return;
                        }
                    }
                }
            }
        }
        graphics.picture_completed().await;
    }

    pub fn size(&self) -> io::Result<Size> {
        self.terminal.size()
    }

    pub fn draw<F>(&mut self, render: F) -> io::Result<FrameTransaction>
    where
        F: FnOnce(&mut Frame<'_>) -> Option<Position>,
    {
        let _zone = crate::tracy_zone!("frame transaction");
        let started = Instant::now();
        self.counters.reset();
        let begin = begin_sync(self.terminal.backend_mut(), self.sync_output);
        if let Err(error) = begin {
            // Continue to finish_sync so a partial successful Begin is always
            // paired with End before returning the write failure.
            return finish_sync(self.terminal.backend_mut(), self.sync_output, Err(error));
        }

        let mut cursor_anchor = None;
        let mut render_elapsed = Duration::ZERO;
        let graphics = &mut self.graphics;
        let images = crate::math_graphics::FrameImages::begin(graphics.as_ref());
        let draw_result = self
            .terminal
            .draw(|frame| {
                let render_started = Instant::now();
                cursor_anchor = render(frame);
                if let Some(graphics) = graphics {
                    graphics.paint(images.take(), frame.buffer_mut());
                }
                render_elapsed = render_started.elapsed();
            })
            .map(|frame| frame.area);
        let frame_result = draw_result.and_then(|viewport| {
            if let Some(graphics) = graphics {
                graphics.submit(self.terminal.backend_mut(), viewport)?;
            }
            if let Some(position) = cursor_anchor {
                self.terminal.set_cursor_position(position)
            } else {
                Ok(())
            }
        });
        finish_sync(self.terminal.backend_mut(), self.sync_output, frame_result)?;
        Ok(FrameTransaction {
            render: render_elapsed,
            total: started.elapsed(),
            io: self.counters.snapshot(),
        })
    }

    pub fn restore(&mut self) -> io::Result<()> {
        if self.restored {
            return Ok(());
        }
        let backend = self.terminal.backend_mut();
        // End first in case a failed frame left the emulator synchronized.
        let sync_result = if self.sync_output {
            execute!(backend, EndSynchronizedUpdate)
        } else {
            Ok(())
        };
        let graphics_result = self
            .graphics
            .as_mut()
            .map_or(Ok(()), |graphics| graphics.clear(backend));
        let result = sync_result.and(graphics_result);
        // Pop on the same screen and at most once, even if another restore step fails.
        #[cfg(unix)]
        let result = if std::mem::take(&mut self.keyboard_flags_pushed) {
            result.and(execute!(
                backend,
                crossterm::event::PopKeyboardEnhancementFlags
            ))
        } else {
            result
        };
        let result = result
            .and(leave_terminal_modes(backend))
            .and(disable_raw_mode());
        remember_success(&mut self.restored, result)
    }
}

impl crate::runtime::ports::TerminalLifecyclePort for TerminalOwner {
    fn restore_terminal(&mut self) -> Result<(), String> {
        self.restore().map_err(|error| error.to_string())
    }
}

impl Drop for TerminalOwner {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_commands_bracket_output() {
        let mut out = Vec::new();
        begin_sync(&mut out, true).unwrap();
        out.write_all(b"frame").unwrap();
        finish_sync(&mut out, true, Ok(())).unwrap();
        assert_eq!(out, b"\x1b[?2026hframe\x1b[?2026l");
    }

    #[test]
    fn disabled_sync_writes_only_frame_data() {
        let mut out = Vec::new();
        begin_sync(&mut out, false).unwrap();
        out.write_all(b"frame").unwrap();
        finish_sync(&mut out, false, Ok(())).unwrap();
        assert_eq!(out, b"frame");
    }

    #[test]
    fn finish_sync_emits_end_but_preserves_first_error() {
        let mut out = Vec::new();
        begin_sync(&mut out, true).unwrap();
        let error =
            finish_sync::<_, ()>(&mut out, true, Err(io::Error::other("draw failed"))).unwrap_err();
        assert_eq!(error.to_string(), "draw failed");
        assert!(out.ends_with(b"\x1b[?2026l"));
    }

    #[test]
    fn failed_restore_remains_retryable_until_one_attempt_succeeds() {
        let mut restored = false;
        assert!(remember_success(&mut restored, Err(io::Error::other("failed"))).is_err());
        assert!(!restored, "a failed attempt must remain retryable");

        remember_success(&mut restored, Ok(())).unwrap();
        assert!(restored, "a successful attempt completes restoration");
    }
}
