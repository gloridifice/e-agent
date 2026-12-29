use super::*;
use crate::{pty::Pty, shell::ShellConfig};
use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    grid::{Dimensions, Scroll},
    term::{Config, Osc52, TermMode},
    vte::ansi::{Processor, Rgb},
};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

mod input;
mod paint;
#[cfg(test)]
mod tests;
use paint::Metrics;

#[derive(Clone)]
pub(crate) struct TerminalTab {
    pub title: String,
    pub cwd: PathBuf,
    view: Entity<Screen>,
    managed: bool,
}

pub(crate) struct TerminalEvents {
    pub started: async_channel::Receiver<Result<(), String>>,
    pub exit: async_channel::Receiver<portable_pty::ExitStatus>,
}

enum Launch {
    Interactive(ShellConfig, Option<PathBuf>),
    Action(std::sync::Arc<crate::desktop::actions::Action>),
}

impl Launch {
    fn open(
        self,
        dir: PathBuf,
        exited: async_channel::Sender<portable_pty::ExitStatus>,
    ) -> anyhow::Result<(Pty, async_channel::Receiver<Vec<u8>>)> {
        match self {
            Self::Interactive(shell, demo_dir) => {
                let (program, args) = shell.command()?;
                let dir = demo_dir.filter(|_| !dir.is_dir()).unwrap_or(dir);
                Pty::open(program, args, dir, 80, 24, exited, &Default::default())
            }
            Self::Action(action) => {
                let program = e_runtime::platform::default_shell();
                #[cfg(windows)]
                let args = vec![
                    "-NoLogo".into(),
                    "-NoProfile".into(),
                    "-Command".into(),
                    action.command.as_str().into(),
                ];
                #[cfg(unix)]
                let args = vec!["-c".into(), action.command.as_str().into()];
                Pty::open(program, args, dir, 80, 24, exited, &action.env)
            }
        }
    }
}

impl TerminalTab {
    pub fn new(
        shell: ShellConfig,
        cwd: PathBuf,
        demo_dir: Option<PathBuf>,
        number: usize,
        w: &mut Window,
        cx: &mut Cx,
    ) -> (Self, async_channel::Receiver<portable_pty::ExitStatus>) {
        let title = format!("{} · {number}", shell.label());
        let (tab, events) = Self::launch(Launch::Interactive(shell, demo_dir), title, cwd, w, cx);
        (tab, events.exit)
    }

    pub(crate) fn action(
        action: std::sync::Arc<crate::desktop::actions::Action>,
        cwd: PathBuf,
        w: &mut Window,
        cx: &mut Cx,
    ) -> (Self, TerminalEvents) {
        let title = action.name.clone();
        Self::launch(Launch::Action(action), title, cwd, w, cx)
    }

    fn launch(
        launch: Launch,
        title: String,
        cwd: PathBuf,
        w: &mut Window,
        cx: &mut Cx,
    ) -> (Self, TerminalEvents) {
        let managed = matches!(launch, Launch::Action(_));
        let (exited, exit) = async_channel::bounded(1);
        let (ready, started) = async_channel::bounded(1);
        let dir = cwd.clone();
        let view = cx.new(|cx: &mut Context<Screen>| {
            let mut screen = Screen::new(w, cx);
            screen.reader = Some(cx.spawn(async move |view, cx| {
                let opened = cx
                    .background_executor()
                    .spawn(async move { launch.open(dir, exited) })
                    .await;
                let Ok(Some(output)) = view.update(cx, |s, cx| {
                    cx.notify();
                    match opened {
                        Ok((pty, output)) => {
                            pty.resize(s.term.columns() as u16, s.term.screen_lines() as u16);
                            s.pty = Some(pty);
                            if let Some(bytes) = s.pending.take().filter(|v| !v.is_empty()) {
                                s.write(bytes);
                            }
                            let _ = ready.try_send(Ok(()));
                            Some(output)
                        }
                        Err(error) => {
                            s.pending = None;
                            let message = format!(
                                "{}: {error:#}",
                                tr("终端启动失败", "Terminal launch failed")
                            );
                            let _ = ready.try_send(Err(message.clone()));
                            s.notice = Some(message);
                            None
                        }
                    }
                }) else {
                    return;
                };
                while let Ok(mut bytes) = output.recv().await {
                    while bytes.len() < 128 * 1024 {
                        let Ok(chunk) = output.try_recv() else { break };
                        bytes.extend_from_slice(&chunk);
                    }
                    if view
                        .update(cx, |s, cx| {
                            s.receive(&bytes, cx);
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(8))
                        .await;
                }
                if !managed {
                    let _ = view.update(cx, |s, cx| {
                        s.notice =
                            Some(tr("终端输出已断开", "Terminal output disconnected").into());
                        cx.notify();
                    });
                }
            }));
            screen
        });
        (
            Self {
                title,
                cwd,
                view,
                managed,
            },
            TerminalEvents { started, exit },
        )
    }

    pub(crate) fn release_process(&self, cx: &mut Cx) {
        self.view.update(cx, |s, cx| {
            s.pty = None;
            cx.notify();
        });
    }

    pub fn busy(&self, cx: &App) -> bool {
        !self.managed && self.view.read(cx).pty.as_ref().is_some_and(Pty::busy)
    }

    pub(crate) fn focus(&self, cx: &App) -> FocusHandle {
        self.view.read(cx).focus.clone()
    }

    pub(super) fn hint_state(&self, cx: &App) -> (bool, bool) {
        let term = &self.view.read(cx).term;
        (
            term.selection.as_ref().is_some_and(|s| !s.is_empty()),
            term.mode().intersects(TermMode::MOUSE_MODE),
        )
    }

    pub(crate) fn composing(&self, cx: &App) -> bool {
        !self.view.read(cx).preedit.is_empty()
    }

    pub(crate) fn body(&self) -> Div {
        div()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .mx(px(12.))
            .mb(px(10.))
            .child(self.view.clone())
    }

    pub(crate) fn key(&self, event: &KeystrokeEvent, cx: &mut Cx) -> bool {
        self.view.update(cx, |s, cx| s.key(event, cx))
    }
}

impl Desktop {
    pub(super) fn terminal_body(key: Key, panel: &crate::desktop::MovablePanel, cx: &Cx) -> Div {
        panel.body().on_mouse_down(
            MouseButton::Right,
            cx.listener(move |s, _, w, cx| {
                cx.stop_propagation();
                let Some(tab) = s.panels.get(&key).and_then(|p| p.as_terminal()) else {
                    return;
                };
                if tab.composing(cx) {
                    return;
                }
                let selected = tab.hint_state(cx).0;
                let copy = tab.view.downgrade();
                let paste = copy.clone();
                s.open_context(
                    vec![
                        Entry::new(tr("复制", "Copy"), move |_, _, cx| {
                            let _ = copy.update(cx, |s, cx| s.copy_selection(cx));
                        })
                        .icon(Glyph::Copy)
                        .keys(if cfg!(target_os = "macos") {
                            primary_key!("C")
                        } else {
                            "Ctrl+Shift+C"
                        })
                        .enabled(selected),
                        Entry::new(tr("粘贴", "Paste"), move |_, _, cx| {
                            let _ = paste.update(cx, Screen::paste);
                        })
                        .icon(Glyph::ClipboardPaste)
                        .keys(primary_key!("V")),
                    ],
                    w,
                    cx,
                );
            }),
        )
    }
}

#[derive(Clone, Default)]
struct Replies(Rc<RefCell<Vec<Event>>>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        if matches!(
            event,
            Event::PtyWrite(_) | Event::ColorRequest(..) | Event::TextAreaSizeRequest(_)
        ) {
            self.0.borrow_mut().push(event);
        }
    }
}

struct Screen {
    term: Term<Replies>,
    processor: Processor,
    replies: Replies,
    metrics: Metrics,
    focus: FocusHandle,
    _blur: Subscription,
    origin: Point<Pixels>,
    preedit: String,
    preedit_selection: std::ops::Range<usize>,
    selecting: bool,
    reporting_click: bool,
    pty: Option<Pty>,
    pending: Option<Vec<u8>>,
    notice: Option<String>,
    reader: Option<Task<()>>,
}

impl Screen {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let blur = cx.on_blur(&focus, w, |s, w, cx| {
            if !s.preedit.is_empty() {
                s.unmark_text(w, cx);
            }
        });
        let replies = Replies::default();
        let metrics = Metrics::default();
        let config = Config {
            osc52: Osc52::Disabled,
            ..Default::default()
        };
        Self {
            term: Term::new(config, &metrics, replies.clone()),
            processor: Processor::new(),
            replies,
            metrics,
            focus,
            _blur: blur,
            origin: Default::default(),
            preedit: String::new(),
            preedit_selection: 0..0,
            selecting: false,
            reporting_click: false,
            pty: None,
            pending: Some(Vec::new()),
            notice: None,
            reader: None,
        }
    }

    fn receive(&mut self, bytes: &[u8], cx: &App) {
        self.processor.advance(&mut self.term, bytes);
        let replies = std::mem::take(&mut *self.replies.0.borrow_mut());
        for event in replies {
            let text = match event {
                Event::PtyWrite(text) => text,
                Event::ColorRequest(index, reply) => {
                    let [_, r, g, b] = self.palette(index, cx).to_be_bytes();
                    reply(Rgb { r, g, b })
                }
                Event::TextAreaSizeRequest(reply) => reply(WindowSize {
                    num_cols: self.metrics.cols,
                    num_lines: self.metrics.rows,
                    cell_width: f32::from(self.metrics.width) as u16,
                    cell_height: f32::from(self.metrics.height) as u16,
                }),
                _ => continue,
            };
            self.write(text.into_bytes());
        }
    }

    fn write(&mut self, bytes: Vec<u8>) {
        if let Some(pty) = &self.pty {
            if let Err(error) = pty.write(bytes) {
                self.notice = Some(error.to_string());
            }
        } else if let Some(pending) = &mut self.pending {
            if pending.len() + bytes.len() <= 1024 * 1024 {
                pending.extend(bytes);
            } else {
                self.notice = Some(tr("终端输入过长", "Terminal input too large").into());
            }
        }
    }
}

impl Render for Screen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let colors = crate::theme::colors(cx);
        div()
            .id("terminal-screen")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .cursor_text()
            .when(
                cfg!(target_os = "macos") && self.preedit.is_empty(),
                |root| {
                    use yummy_gpui::kit::base::input::{Copy, Paste};
                    root.on_action(cx.listener(|s, _: &Paste, _, cx| s.paste(cx)))
                        .when(
                            self.term.selection.as_ref().is_some_and(|s| !s.is_empty()),
                            |root| {
                                root.on_action(cx.listener(|s, _: &Copy, _, cx| {
                                    s.copy_selection(cx);
                                }))
                            },
                        )
                },
            )
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::wheel))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, cx| {
                        view.update(cx, |s, cx| {
                            w.handle_input(
                                &s.focus,
                                ElementInputHandler::new(bounds, view.clone()),
                                cx,
                            );
                            s.origin = bounds.origin;
                            let metrics = Metrics::new(bounds.size, w, cx);
                            if s.metrics.cols != metrics.cols || s.metrics.rows != metrics.rows {
                                s.term.resize(metrics);
                                if let Some(pty) = &s.pty {
                                    pty.resize(metrics.cols, metrics.rows);
                                }
                            }
                            s.metrics = metrics;
                            s.paint(bounds, w, cx);
                        });
                    },
                )
                .size_full(),
            )
            .children(self.notice.clone().map(|text| {
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .bg(rgb(colors.surface))
                    .text_color(rgb(colors.text_secondary))
                    .p(px(6.))
                    .child(text)
            }))
    }
}
