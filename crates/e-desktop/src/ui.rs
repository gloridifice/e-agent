use crate::{
    content,
    desktop::Desktop,
    layout::{Dock, DropTarget, Edge, Id, Layout, Rect, Zone},
    motion::Transition,
    port::{Command, Key, Status},
    typography::{self, mono, mono_font, text as type_size},
};
use e_native_ui::Glyph;
pub(crate) use e_native_ui::components::surface::Surface;
use e_native_ui::components::{
    action::{
        SIDEBAR_TOOL_SIZE, button, ghost_button, sidebar_tool, sidebar_tool_with_hover, tool,
    },
    column, glyph,
    input::text_input,
    row,
    scroll_edge::ScrollEdge,
};
use std::time::{Duration, Instant};
use yummy_gpui::{
    IconButton, chrome,
    kit::{
        assets::IconNamed,
        component::{Disableable, Size as InputSize},
        prelude::FluentBuilder,
        *,
    },
};
#[cfg(target_os = "linux")]
mod linux_chrome;

pub(crate) const TITLE_HEIGHT: f32 = 36.;

macro_rules! primary_key {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("⌘", $key)
        } else {
            concat!("Ctrl+", $key)
        }
    };
}

mod bot;
pub(crate) use bot::BotUi;
pub(crate) mod bot_art;
mod branches;
pub(crate) mod citations;
mod files;
pub(crate) use files::{AttachmentPeek, Deck};
pub(crate) use images::deck::CardImages;
mod images;
mod imports;
pub(crate) use branches::Branches;
pub(crate) use images::{Gallery, ReplyImages, Viewer, activity_gallery};
mod completion;
pub(crate) mod composer;
pub(crate) use completion::Completion;
pub(crate) use composer::{InputHistory, activity::ComposerActivity};
mod commands;
mod conversation;
pub(crate) use conversation::{questions::QuestionPanel, queue::steering_bubble};
mod devices;
pub(crate) use devices::DeviceState;
mod dictation;
pub(crate) use dictation::Dictation;
mod effects;
use effects::{interactive, marker, mix, status};
mod gestures;
mod grab;
mod hints;
mod menus;
mod navigation;
mod paging;
mod project_history;
pub(crate) use project_history::{HistoryKind, ProjectHistory};
mod sidebar;
mod statistics;
mod usage;
use sidebar::Source;
pub(crate) use statistics::Statistics;
pub(crate) use usage::Usage;
mod terminal;
mod toasts;
use crate::i18n::tr;
pub(crate) use effects::TabMotion;
pub use gestures::Drag;
pub use menus::Menu;
pub(crate) use menus::{ContextMenu, Entry, FontPicker, ModelPicker, SettingsView, ShortcutMenu};
pub(crate) use navigation::Navigation;
use navigation::Track;
use paging::PageTarget;
pub(crate) use paging::Paging;
pub(crate) use terminal::TerminalTab;

use e_native_ui::components::motion::NAV_HOVER;
const WORKSPACE_INSET: f32 = 8.;
const PROJECT_INSET: Pixels = px(4.);
const PROJECT_HEADER: f32 = 29.;
const CHEVRON: f32 = 12.;

type TreeRow = (Key, Option<String>);

fn project_gap(reveal: f32) -> f32 {
    4. + 3. * reveal
}

fn agent_group_height(extent: f32, row_height: f32, child_height: f32) -> f32 {
    let bottom = (row_height - child_height) * 0.5;
    extent * child_height + bottom * extent.min(1.)
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum ProjectKey {
    Local(std::path::PathBuf),
    Remote(e_client::directory::WorkspaceKey),
}

impl ProjectKey {
    fn temporary(&self) -> bool {
        matches!(self, Self::Local(path) if path.as_os_str().is_empty())
    }

    fn scope(&self) -> ElementId {
        match self {
            Self::Local(path) => std::sync::Arc::<std::path::Path>::from(path.as_path()).into(),
            Self::Remote(ws) => {
                format!("remote-{}-{}", ws.server.fingerprint(), ws.workspace).into()
            }
        }
    }
}

struct ProjectFrame {
    bot: Option<Key>,
    project: effects::SlotFrame<ProjectKey, usize>,
    footer: bool,
    sessions: Vec<effects::SlotFrame<TreeRow, f32>>,
    top: f32,
    branch_top: f32,
    height: f32,
    expanded: bool,
    reveal: f32,
}

fn worktree_label(
    id: String,
    text: String,
    count: bool,
    opacity: f32,
    w: &mut Window,
    cx: &App,
) -> Div {
    let t = effects::changed(id, text.clone(), 180., w, cx);
    row()
        .min_w_0()
        .gap(px(4.))
        .mr(px(5.))
        .opacity(opacity)
        .text_color(rgb(crate::theme::colors(cx).text_muted))
        .text_size(type_size(if count { 11. } else { 10. }))
        .when(count, |row| row.child(glyph(Glyph::GitBranch, 12.)))
        .child(
            div()
                .relative()
                .top(px(5. * (1. - t)))
                .opacity(t)
                .min_w_0()
                .truncate()
                .child(text),
        )
}

pub(crate) const CHAT_MIN: f32 = 360.;
const CHAT_MAX: f32 = 920.;
pub(crate) const PREVIEW_MIN: f32 = 160.;
fn action_inset(radius: crate::theme::Radius) -> Pixels {
    px(16.).max(px(radius.xl.into()))
}
type Cx<'a> = Context<'a, Desktop>;

fn place(r: Rect) -> Div {
    div()
        .absolute()
        .left(px(r.x))
        .top(px(r.y))
        .w(px(r.w))
        .h(px(r.h))
}
fn agent_mark(backend: e_runtime::BackendId) -> Svg {
    svg()
        .path(format!("agents/{}.svg", backend.name()))
        .flex_shrink_0()
}
fn click(
    cx: &Cx,
    f: impl Fn(&mut Desktop, &mut Window, &mut Cx) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |s, _, w, cx| {
        cx.stop_propagation();
        f(s, w, cx);
        cx.notify();
    })
}

fn state_label(checked: bool, cx: &App) -> Div {
    let label = if checked {
        tr("开", "On")
    } else {
        tr("关", "Off")
    };
    e_native_ui::components::form::secondary_label(label, cx).flex_none()
}

fn switch_row(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    copy: Div,
    checked: bool,
    cx: &App,
) -> e_native_ui::components::form::Toggle {
    e_native_ui::components::form::Toggle::new(id, title, checked)
        .outlined()
        .content(
            row()
                .min_w_0()
                .min_h(px(32.))
                .gap(px(12.))
                .child(copy.flex_1())
                .child(state_label(checked, cx)),
        )
}

fn disclosure(
    id: impl Into<ElementId>,
    title: impl IntoElement,
    open: bool,
    cx: &Cx,
    change: impl Fn(&mut Desktop, bool) + Clone + 'static,
) -> yummy_gpui::CollapsiblePanel {
    let id = id.into();
    let keyboard = change.clone();
    let title = row()
        .flex_1()
        .min_w_0()
        .id((id.clone(), "title"))
        .tab_index(0)
        .on_key_down(cx.listener(move |s, event: &KeyDownEvent, _, cx| {
            if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                cx.stop_propagation();
                keyboard(s, !open);
                cx.notify();
            }
        }))
        .child(title);
    e_native_ui::components::surface::collapsible_panel(id, title, cx)
        .flex_none()
        .open(open)
        .on_open_change(cx.listener(move |s, next: &bool, _, cx| {
            change(s, *next);
            cx.notify();
        }))
}

fn workspace_label() -> &'static str {
    tr("打开工作区文件夹", "Open workspace folder")
}

fn open_workspace(path: &std::path::Path, cx: &mut App) {
    let path = path.to_owned();
    cx.spawn(async move |cx| {
        let folder = cx
            .background_executor()
            .spawn(async move { path.is_dir().then_some(path) })
            .await;
        if let Some(folder) = folder {
            cx.update(|cx| cx.open_with_system(&folder));
        }
    })
    .detach();
}

fn elapsed_label(seconds: u64) -> String {
    e_runtime::format_duration_ms(seconds.saturating_mul(1_000))
}
fn drafted(c: &crate::desktop::Chat, cx: &App) -> bool {
    c.session.status == Status::Idle
        && c.session.connection_error.is_none()
        && c.session.decision.is_none()
        && c.composer.pending.is_none()
        && c.session.waiting.is_empty()
        && (!c.composer.attachments.files.is_empty()
            || c.composer
                .editor
                .as_ref()
                .is_some_and(|e| !e.read(cx).value().trim().is_empty()))
}
fn draft_icon(cx: &App) -> Div {
    row()
        .size(px(14.))
        .justify_center()
        .flex_shrink_0()
        .child(glyph(Glyph::Pencil, 12.).text_color(rgb(crate::theme::colors(cx).text_muted)))
}
fn status_icon(state: Status, cx: &App) -> Div {
    use e_native_ui::components::feedback::{Indicator, indicator};
    indicator(
        match state {
            Status::Idle => Indicator::Idle,
            Status::ChildrenOnly => Indicator::Background,
            Status::Working => Indicator::Working,
            Status::Blocked | Status::Failed => Indicator::Blocked,
            Status::Unread => Indicator::Complete,
        },
        cx,
    )
}
// GPUI clips children to rectangles. Edge-to-edge fills must follow the frame themselves.
fn frame_corners(w: &Window, cx: &App) -> Corners<Pixels> {
    if cfg!(target_os = "linux") && !w.is_maximized() && !w.is_fullscreen() {
        component::window_corner_radii(w, cx)
    } else {
        Corners::default()
    }
}

fn dialog_backdrop(progress: f32, bottom: Pixels, w: &Window, cx: &App) -> Div {
    let corners = frame_corners(w, cx);
    e_native_ui::components::form::dialog_backdrop(progress)
        .bottom(bottom)
        .rounded_tl(corners.top_left)
        .rounded_tr(corners.top_right)
        .when(bottom == px(0.), |layer| {
            layer
                .rounded_bl(corners.bottom_left)
                .rounded_br(corners.bottom_right)
        })
}

fn client_bounds(w: &Window) -> Bounds<Pixels> {
    let bounds = Bounds::new(Point::default(), w.viewport_size());
    #[cfg(target_os = "linux")]
    {
        // GPUI's client frame adds a one-pixel border inside each untiled shadow.
        let inset = |&pad: &Pixels| if pad > px(0.) { -pad - px(1.) } else { pad };
        bounds.extend(component::window_paddings(w).map(inset))
    }
    #[cfg(not(target_os = "linux"))]
    bounds
}

impl Desktop {
    fn sidebar_dialog_size(&self, w: &Window) -> (Pixels, Pixels, Pixels, bool) {
        let view = client_bounds(w).size;
        let width = px(900.).min(view.width - px(24.)).max(px(0.));
        let height = px(700.)
            .min(view.height - self.key_hint_height(w) - px(24.))
            .max(px(0.));
        let compact = width < px(760.) || w.rem_size() > px(21.);
        let rail = if compact {
            px(58.)
        } else if self.language == crate::i18n::Language::English {
            px(72.) + w.rem_size() * 9.
        } else {
            px(200.)
        };
        (width, height, rail, compact)
    }

    fn animated_title(&self, key: Key, title: SharedString, w: &Window) -> Div {
        let previous = self
            .chats
            .get(&key)
            .and_then(|c| c.motion.old_title.as_ref())
            .filter(|_| !self.reduced && !self.system_reduced)
            .map(|(old, at)| (old, *at));
        crate::motion::slide_label(
            &title,
            previous,
            |label| div().min_w_0().truncate().child(label.clone()),
            w,
        )
    }
    fn titlebar(&self, w: &mut Window, cx: &mut Cx) -> Div {
        let colors = crate::theme::colors(cx);
        let mut bar = row()
            .h(px(TITLE_HEIGHT))
            .w_full()
            .pl(px(8.))
            .gap(px(4.))
            .when(cfg!(target_os = "macos") && !w.is_fullscreen(), |bar| {
                bar.pl(px(78.)).child(
                    div()
                        .w(px(1.))
                        .h(px(14.))
                        .mr(px(4.))
                        .bg(rgb(colors.text).opacity(0.16)),
                )
            })
            .text_color(rgb(colors.text_secondary))
            .child(
                self.title_button(
                    Menu::Settings,
                    ghost_button(w, cx, "settings")
                        .w(px(24.))
                        .px_0()
                        .justify_center()
                        .role(Role::Button)
                        .aria_label(tr("设置", "Settings"))
                        .child(glyph(Glyph::Settings, 15.)),
                    0,
                    w,
                    cx,
                ),
            );
        for (i, (text, menu)) in [
            (tr("文件", "File"), Menu::File),
            (tr("编辑", "Edit"), Menu::Edit),
            (tr("视图", "View"), Menu::View),
            (tr("帮助", "Help"), Menu::Help),
        ]
        .into_iter()
        .enumerate()
        {
            let trigger = ghost_button(w, cx, ("main-menu", i))
                .role(Role::Button)
                .aria_label(text)
                .child(text);
            bar = bar.child(self.title_button(menu, trigger, i + 1, w, cx));
        }
        #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
        {
            bar = bar.children(self.update_button(w, cx));
        }
        if self.demo {
            bar = bar.child(
                div()
                    .ml(px(10.))
                    .text_size(type_size(11.))
                    .text_color(rgb(colors.text_muted))
                    .child(tr("模拟数据", "Demo")),
            );
        }
        #[cfg(all(windows, target_arch = "x86_64"))]
        if let Some(tag) = self.update.label() {
            bar = bar.child(
                div()
                    .ml(px(6.))
                    .min_w_0()
                    .truncate()
                    .text_size(type_size(11.))
                    .text_color(rgb(colors.text_muted))
                    .child(format!("{} · {tag}", tr("更新演练", "Update rehearsal"))),
            );
        }
        let stamp = crate::local_package_label().map(|label| {
            div()
                .ml_auto()
                .mr(px(8.))
                .min_w_0()
                .truncate()
                .text_size(type_size(11.))
                .text_color(rgb(colors.text_muted))
                .child(label)
        });
        let drag = chrome::title_drag_space().when(stamp.is_some(), |drag| drag.min_w_0());
        #[cfg(target_os = "linux")]
        let drag = linux_chrome::drag_space(drag, "menu-drag", w, cx);
        #[cfg(target_os = "macos")]
        let drag = drag.child(
            component::TitleBar::new()
                .h(px(TITLE_HEIGHT))
                .pl_0()
                .border_0()
                .bg(transparent_black())
                .children(stamp),
        );
        #[cfg(not(target_os = "macos"))]
        let drag = drag.when_some(stamp, |drag, stamp| drag.flex().items_center().child(stamp));
        bar = bar.children(self.voice_indicator(w, cx)).child(drag);
        #[cfg(target_os = "windows")]
        {
            let controls = chrome::window_controls(w, cx, |_, w, _| w.remove_window());
            // Keyboard activation of a caption button can show a hidden HWND.
            bar = bar.child(
                controls.when(cx.has_global::<crate::hidden::Hidden>(), |controls| {
                    controls.capture_key_down(|event, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            cx.stop_propagation();
                        }
                    })
                }),
            );
        }
        bar
    }
    fn conversation_search(&self, has_query: bool, w: &mut Window, cx: &Cx) -> impl IntoElement {
        let colors = crate::theme::colors(cx);
        e_native_ui::components::input::search_field(
            &self.search,
            tr("搜索会话", "Search conversations"),
            cx,
            |input| input.context_menu(menus::text_context(cx, self.search.clone())),
        )
        .mx(px(12.))
        .mt(px(4.))
        .mb(px(12.))
        .when(has_query, |el| {
            el.child(
                sidebar_tool(
                    w,
                    cx,
                    "clear-search",
                    Glyph::Close,
                    tr("清空搜索", "Clear search"),
                )
                .on_click(click(cx, |s, w, cx| {
                    s.search.update(cx, |input, cx| {
                        input.set_value("", w, cx);
                        input.focus(w, cx);
                    });
                })),
            )
        })
        .when(!has_query, |el| {
            el.child(
                div()
                    .text_size(mono(cx, 10.))
                    .text_color(rgb(colors.text_muted))
                    .font(mono_font(cx))
                    .child(self.shortcuts.hint(e_frontend::key_mapping::Action::Search)),
            )
        })
    }
    fn explorer(&mut self, width: f32, show_actions: bool, w: &mut Window, cx: &mut Cx) -> Div {
        let colors = crate::theme::colors(cx);
        let radius = crate::theme::radius(cx);
        let search = self.search.read(cx);
        let q = search.value();
        let show_search = !q.is_empty() || search.focus_handle(cx).is_focused(w);
        let head = row()
            .pl(px(20.))
            .pr(action_inset(radius))
            .h(px(30.))
            .flex_shrink_0()
            .justify_between()
            .text_color(rgb(colors.text_secondary))
            .text_size(type_size(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(tr("项目", "Projects")),
            );
        let head = head
            .when(show_actions, |head| {
                #[cfg(any(debug_assertions, feature = "device-entry"))]
                let head = head.when(e_runtime::lan::SUPPORTED || self.demo, |row| {
                    row.child(self.device_globe(w, cx))
                });
                let open = self.active_menu() == Some(Menu::History(HistoryKind::Projects));
                head.child(
                    sidebar_tool(
                        w,
                        cx,
                        "project-usage-statistics",
                        Glyph::ChartNoAxesColumn,
                        tr("使用统计", "Usage statistics"),
                    )
                    .on_click(click(cx, |s, w, cx| s.open_statistics(None, w, cx))),
                )
                .child(self.history_trigger(None, open, w, cx))
            })
            .child(
                sidebar_tool(
                    w,
                    cx,
                    "add-project",
                    Glyph::Folder,
                    tr("添加项目文件夹", "Add project folder"),
                )
                .on_click(click(cx, |s, w, cx| s.choose(None, w, cx))),
            );
        let list = column()
            .flex_1()
            .id("projects")
            .overflow_y_scroll()
            .track_scroll(&self.project_scroll)
            .px(px(12.))
            .pb(px(16.));
        let mut grouped = self.session_groups(&q);
        let mut remote = std::collections::HashMap::new();
        let remote_projects: Vec<_> = self
            .devices
            .data
            .projects
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let keys = self.remote_keys(p, &q);
                if !q.is_empty() && keys.is_empty() {
                    return None;
                }
                remote.insert(p.key.clone(), keys);
                Some((ProjectKey::Remote(p.key.clone()), i))
            })
            .collect();
        let has_matches = !grouped.is_empty() || !remote_projects.is_empty();
        let candidate = self
            .navigation
            .as_ref()
            .filter(|p| p.track == Track::Sidebar)
            .map(|p| p.key);
        let followed = candidate.unwrap_or(self.current);
        let follow = w.with_global_id("active-session".into(), |id, w| {
            let current = self.current;
            w.with_element_state(id, |previous: Option<(Key, Option<Key>)>, _| {
                // Cancelling a candidate on mouse-down must not move the row before mouse-up.
                let follow = previous.is_none_or(|(old, pending)| {
                    current != old || (candidate.is_some() && candidate != pending)
                });
                (follow, (current, candidate))
            })
        });
        let projects = self
            .projects
            .iter()
            .enumerate()
            .filter(|(_, path)| {
                (q.is_empty() || grouped.contains_key(*path))
                    && (!q.trim().is_empty() || !self.hidden_projects.contains_key(*path))
            })
            .map(|(i, path)| (path.clone(), i));
        let projects = std::iter::once((std::path::PathBuf::new(), usize::MAX)).chain(projects);
        let projects = projects
            .map(|(path, i)| (ProjectKey::Local(path), i))
            .chain(remote_projects);
        let projects = effects::slots("project-motion", projects, q.is_empty(), w, cx);
        let mut frames = Vec::with_capacity(projects.len());
        let row_height = effects::row_height(w);
        let mut total = 0.;
        let mut gap = 0.;
        let mut target_top = None;
        for project in projects {
            let (expanded, keys, footer) = match &project.key {
                ProjectKey::Local(path) => (
                    !self.collapsed.contains(path) || !q.is_empty(),
                    grouped.remove(path).unwrap_or_default(),
                    false,
                ),
                ProjectKey::Remote(ws) => {
                    if !project.active {
                        continue;
                    }
                    let keys = remote.remove(ws).unwrap_or_default();
                    let page = self
                        .remote
                        .get(ws)
                        .filter(|_| self.online(&self.devices.data.projects[project.data]));
                    let expanded = page.is_some_and(|p| p.expanded || !q.is_empty());
                    let footer = q.is_empty()
                        && expanded
                        && page.is_some_and(|p| {
                            keys.is_empty()
                                || p.loading.is_some()
                                || p.error.is_some()
                                || p.next.is_some()
                        });
                    (expanded, keys, footer)
                }
            };
            let bot = keys
                .first()
                .copied()
                .filter(|k| self.bot_profile(*k).is_some());
            let target = f32::from(expanded);
            let reveal = self
                .heights
                .entry(project.key.clone())
                .or_insert_with(|| Transition::new(target))
                .sample(target, 150., !cx.reduce_motion() && q.is_empty(), w);
            let sessions = if project.active
                && reveal > 0.
                && !matches!(&project.key, ProjectKey::Remote(ws) if !self.remote_online(ws))
            {
                w.with_element_namespace(project.key.scope(), |w| {
                    effects::slots(
                        "session-motion",
                        keys.into_iter().flat_map(|key| {
                            let agents = self.chats[&key]
                                .session
                                .children
                                .iter()
                                .filter(|child| {
                                    !child.task.command && child.task.watch_target.is_none()
                                })
                                .map(move |child| ((key, Some(child.task.task.clone())), 0.));
                            std::iter::once(((key, None), 0.)).chain(agents)
                        }),
                        q.is_empty(),
                        w,
                        cx,
                    )
                })
            } else {
                Vec::new()
            };
            let top = total + gap;
            let branch_top = if project.key.temporary() {
                top
            } else {
                top + PROJECT_HEADER * project.extent
            };
            let mut height = 0.;
            let child_height = effects::agent_row_height(w);
            for group in sessions.chunk_by(|a, b| a.key.0 == b.key.0) {
                let mut children = 0.;
                for session in group {
                    if session.key.1.is_some() {
                        children += session.extent;
                    } else {
                        if follow && expanded && session.active && session.key.0 == followed {
                            target_top = Some(branch_top + height);
                        }
                        height +=
                            session.extent * bot::height(row_height, bot == Some(session.key.0));
                    }
                }
                height += agent_group_height(children, row_height, child_height);
            }
            if footer {
                height += row_height;
            }
            height *= reveal;
            total = branch_top + height;
            gap = if project.active {
                project_gap(reveal)
            } else {
                project_gap(0.) * project.extent
            };
            frames.push(ProjectFrame {
                bot,
                project,
                footer,
                sessions,
                top,
                branch_top,
                height,
                expanded,
                reveal,
            });
        }
        let line = self.preview_sidebar(&mut frames, w, cx);
        let pinned = self.project_header(&frames[0], true, w, cx);
        // The pinned temporary header can leave an empty branch and a gap
        // before the first scrolling project.
        let first_content = frames
            .iter()
            .find(|f| f.branch_top + f.height > f.top)
            .map(|f| px(f.top));
        let view = cx.entity();
        let scroll = self.project_scroll.clone();
        // Prepaint sees the current viewport and the clamped offset, even after a search or resize.
        let tree = canvas(
            move |mut bounds, w, cx| {
                let viewport = scroll.bounds();
                if let Some(top) = target_top
                    && viewport.size.height > px(0.)
                {
                    let y = bounds.top() + px(top);
                    let delta = (viewport.top() - y).max(px(0.))
                        + (viewport.bottom() - y - px(row_height - 1.)).min(px(0.));
                    let offset = scroll.offset();
                    let next = (offset.y + delta).clamp(-scroll.max_offset().y, px(0.));
                    scroll.set_offset(point(offset.x, next));
                    bounds.origin.y += next - offset.y;
                }
                let start = f32::from(viewport.top() - bounds.top());
                let end = f32::from(viewport.bottom() - bounds.top());
                let mut content = view
                    .update(cx, |s, cx| {
                        let rows = s.project_rows(frames, start..end, candidate, w, cx);
                        if let Some(y) = line {
                            rows.child(
                                div()
                                    .absolute()
                                    .top(px(y))
                                    .w_full()
                                    .h(px(2.))
                                    .bg(rgb(crate::theme::colors(cx).accent)),
                            )
                        } else {
                            rows
                        }
                    })
                    .into_any_element();
                content.prepaint_as_root(
                    bounds.origin,
                    bounds.size.map(AvailableSpace::Definite),
                    w,
                    cx,
                );
                content
            },
            |_, mut content, w, cx| content.paint(w, cx),
        )
        .h(px(total))
        .flex_none();
        column()
            .flex_1()
            .when(show_search, |el| {
                el.child(self.conversation_search(!q.is_empty(), w, cx))
            })
            .child(head)
            .child(column().flex_shrink_0().px(px(12.)).child(pinned))
            .child(list.child(tree).when(!has_matches && !q.is_empty(), |l| {
                l.child(
                    div()
                        .p(px(12.))
                        .text_color(rgb(colors.text_muted))
                        .child(tr("没有匹配的会话", "No matching conversations")),
                )
            }))
            .children(first_content.map(|top| {
                ScrollEdge::dock(cx)
                    .leading_space(top)
                    .tracked(&self.project_scroll)
            }))
            .children(self.usage.footer(width, w, cx))
    }
    fn project_header(
        &self,
        frame: &ProjectFrame,
        filtered: bool,
        w: &mut Window,
        cx: &Cx,
    ) -> AnyElement {
        let colors = crate::theme::colors(cx);
        let project = &frame.project.key;
        let i = frame.project.data;
        let expanded = frame.expanded;
        let temporary = project.temporary();
        let remote = match project {
            ProjectKey::Remote(ws) => self.devices.data.projects.get(i).filter(|p| &p.key == ws),
            ProjectKey::Local(_) => None,
        };
        let local = matches!(project, ProjectKey::Local(_));
        let online = local || remote.is_some_and(|p| self.online(p));
        let context_project = project.clone();
        let folder =
            glyph(Glyph::Folder, 15.).when(temporary, |icon| icon.path("temporary-session.svg"));
        let project_icon = if local {
            folder.into_any_element()
        } else {
            div()
                .relative()
                .flex_none()
                .size(px(15.))
                .child(folder)
                .child(
                    row()
                        .absolute()
                        .bottom(px(-1.))
                        .right(px(-2.))
                        .size(px(11.))
                        .justify_center()
                        .rounded_full()
                        .bg(rgb(colors.background))
                        .child(glyph(Glyph::Globe, 10.)),
                )
                .into_any_element()
        };
        let name = match project {
            ProjectKey::Local(_) if temporary => tr("临时会话", "Temporary sessions").to_owned(),
            ProjectKey::Local(path) => e_runtime::bot::project_label(path),
            ProjectKey::Remote(_) => remote.map(|p| p.label.clone()).unwrap_or_default(),
        };
        if !frame.project.active {
            return div()
                .flex_none()
                .overflow_hidden()
                .h(px(PROJECT_HEADER * frame.project.extent))
                .child(
                    row()
                        .h(px(PROJECT_HEADER))
                        .gap(px(8.))
                        .pl(px(24.))
                        .child(project_icon)
                        .child(div().truncate().child(name)),
                )
                .into_any_element();
        }
        let scope = project.scope();
        let (header, hover) = interactive(scope.clone(), w, cx);
        let history_open = self.active_menu() == Some(Menu::History(HistoryKind::Conversations))
            && matches!(project, ProjectKey::Local(path) if self.menu_project.as_ref() == Some(path));
        let over = if history_open { 1. } else { hover };
        let angle = w.with_element_namespace(scope, |w| {
            effects::fade("project-chevron", expanded, 150., w, cx)
        });
        header
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, _, w, cx| {
                    cx.stop_propagation();
                    match &context_project {
                        ProjectKey::Local(_) if !temporary => s.project_context(i, w, cx),
                        ProjectKey::Remote(ws) => s.remote_project_context(ws, w, cx),
                        _ => {}
                    }
                    cx.notify();
                }),
            )
            .relative()
            .h(px(PROJECT_HEADER))
            .flex_shrink_0()
            .gap(px(4.))
            .px(PROJECT_INSET)
            .child(
                row()
                    .id((if local { "project" } else { "remote-project" }, i))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .cursor_pointer()
                    .gap(px(8.))
                    .text_color(rgb(colors.text_secondary))
                    .child(
                        glyph(Glyph::ChevronRight, CHEVRON)
                            .rotate(Radians(std::f32::consts::FRAC_PI_2 * angle)),
                    )
                    .child(project_icon)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(if online {
                                colors.text
                            } else {
                                colors.text_muted
                            }))
                            .child(name),
                    )
                    .map(|row| match project {
                        ProjectKey::Local(path) => {
                            let row = row.when(!temporary, |row| {
                                row.child(self.branches.label(project, over, cx))
                            });
                            Source::Project(path.clone()).bind(row, !temporary && !filtered, cx)
                        }
                        ProjectKey::Remote(ws) => {
                            let ws = ws.clone();
                            row.when(online, |row| {
                                row.child(self.branches.label(project, over, cx))
                            })
                            .when_some(remote, |r, p| {
                                r.tooltip(e_native_ui::components::tooltip(
                                    self.remote_project_tip(p),
                                ))
                            })
                            .when(online, |r| {
                                r.tab_index(0)
                                    .focus_visible(move |b| b.bg(rgb(colors.hover)))
                                    .on_click(click(cx, move |s, _, cx| {
                                        s.open_remote_project(ws.clone(), cx)
                                    }))
                            })
                        }
                    }),
            )
            .child(
                row()
                    .absolute()
                    .right(PROJECT_INSET)
                    .h_full()
                    .justify_end()
                    .opacity(over)
                    .when(over > 0., |action| {
                        let action = action
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
                        let action = action
                            .when_some(remote, |a, p| self.remote_project_actions(a, p, w, cx));
                        let target = project.clone();
                        action
                            .when(local && !temporary, |action| {
                                let ProjectKey::Local(path) = project else {
                                    return action;
                                };
                                let copy_path = path.clone();
                                let folder = path.clone();
                                action
                                    .child(
                                        sidebar_tool(
                                            w,
                                            cx,
                                            ("project-copy-path", i),
                                            Glyph::Copy,
                                            tr(
                                                "复制工作区绝对路径",
                                                "Copy absolute workspace path",
                                            ),
                                        )
                                        .on_click(click(
                                            cx,
                                            move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copy_path.to_string_lossy().into_owned(),
                                                ));
                                            },
                                        )),
                                    )
                                    .child(
                                        sidebar_tool(
                                            w,
                                            cx,
                                            ("project-folder", i),
                                            Glyph::FolderOpen,
                                            workspace_label(),
                                        )
                                        .on_click(click(cx, move |_, _, cx| {
                                            open_workspace(&folder, cx)
                                        })),
                                    )
                                    .child(self.history_trigger(Some(path), history_open, w, cx))
                            })
                            .when(online, |action| {
                                action.child(
                                    sidebar_tool(
                                        w,
                                        cx,
                                        (if local { "new" } else { "remote-new" }, i),
                                        Glyph::Plus,
                                        tr("新建会话", "New conversation"),
                                    )
                                    .on_click(click(
                                        cx,
                                        move |s, w, cx| match &target {
                                            ProjectKey::Local(dir) => {
                                                s.create(dir.clone(), None, w, cx)
                                            }
                                            ProjectKey::Remote(ws) => {
                                                s.start_remote_project(ws, w, cx)
                                            }
                                        },
                                    )),
                                )
                            })
                    }),
            )
            .into_any_element()
    }
    fn agent_tree_row(
        &self,
        key: Key,
        id: String,
        has_next: bool,
        w: &mut Window,
        cx: &Cx,
    ) -> Stateful<Div> {
        let c = &self.chats[&key].session;
        let child = c
            .children
            .iter()
            .find(|child| child.task.task == id)
            .expect("live child row");
        let task = &child.task;
        let colors = crate::theme::colors(cx);
        let (line, hover) = interactive(format!("tree-child:{key}:{id}"), w, cx);
        let over = if c.connected && c.controller && !task.returning() {
            hover
        } else {
            0.
        };
        let mut action = row()
            .relative()
            .justify_end()
            .min_w(SIDEBAR_TOOL_SIZE)
            .max_w(relative(0.55))
            .h_full();
        if let Some(branch) = &task.worktree_branch {
            action = action.child(worktree_label(
                format!("branch:{key}:{id}"),
                branch.clone(),
                false,
                1. - over,
                w,
                cx,
            ));
        }
        if over > 0. {
            action = action.child(
                row().absolute().right_0().opacity(over).child(
                    sidebar_tool(
                        w,
                        cx,
                        SharedString::from(format!("stop-tree-child:{key}:{id}")),
                        Glyph::Square,
                        tr("停止子代理", "Stop child agent"),
                    )
                    .on_click(click(cx, move |s, _, _| {
                        s.dispatch(Command::CancelChild(key, id.clone()));
                    })),
                ),
            );
        }
        let guide = || div().absolute().left(px(16.5)).top_0();
        let bark = rgb(colors.activity_detail);
        line.pl(px(33.))
            .pr(PROJECT_INSET)
            .gap(px(8.))
            .text_size(type_size(12.))
            .text_color(rgb(colors.text_secondary))
            .when(has_next, |line| {
                line.child(guide().w(px(1.)).h_full().bg(bark))
            })
            .child(
                guide()
                    .w(px(11.))
                    .h(relative(0.5))
                    .border_l_1()
                    .border_b_1()
                    .border_color(bark)
                    .rounded_bl(px(6.)),
            )
            .child(
                row()
                    .min_w_0()
                    .flex_1()
                    .gap(px(4.))
                    .child(div().min_w_0().truncate().child(task.label.clone()))
                    .when(task.returning(), |name| {
                        name.child(content::callback::arrow(colors.text_secondary))
                    })
                    .when(!task.returning() && child.waiting, |name| {
                        name.child(status_icon(Status::Blocked, cx))
                    })
                    .when(
                        !task.returning() && task.retrying && !child.waiting,
                        |name| {
                            name.child(glyph(Glyph::RefreshCw, 13.).text_color(rgb(colors.warning)))
                        },
                    ),
            )
            .child(action)
    }
    fn project_rows(
        &mut self,
        frames: Vec<ProjectFrame>,
        viewport: std::ops::Range<f32>,
        candidate: Option<Key>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Div {
        let colors = crate::theme::colors(cx);
        let radius = crate::theme::radius(cx);
        let row_height = effects::row_height(w);
        let child_height = effects::agent_row_height(w);
        let mut list = div().relative().size_full();
        let mut visible = Vec::new();
        let mut mounted = Vec::new();
        let filtered = !self.search.read(cx).value().is_empty();
        for frame in frames {
            let temporary = frame.project.key.temporary();
            let top = frame.top;
            let branch_top = frame.branch_top;
            if branch_top + frame.height <= viewport.start || top >= viewport.end {
                continue;
            }
            let mut group = column()
                .absolute()
                .top(px(top))
                .w_full()
                .opacity(frame.project.opacity);
            if !temporary {
                if branch_top > viewport.start {
                    group = group.child(self.project_header(&frame, filtered, w, cx));
                    if frame.project.active {
                        match &frame.project.key {
                            ProjectKey::Local(path) => visible.push(path.clone()),
                            ProjectKey::Remote(ws) if self.remote_online(ws) => {
                                mounted.push(ws.clone())
                            }
                            _ => (),
                        }
                    }
                } else {
                    group = group.top(px(branch_top));
                }
            }
            let ProjectFrame {
                project,
                sessions,
                height,
                reveal,
                expanded,
                ..
            } = frame;
            let mut rows = column().relative().flex_1().h_full().opacity(reveal);
            if height > 0. && branch_top < viewport.end {
                let scope = project.key.scope();
                let mut selected = None;
                let mut y = 0.;
                let mut group_end = 0.;
                let mut shift = 0.;
                let mut sessions = sessions.into_iter();
                while let Some(effects::SlotFrame {
                    key: (key, child),
                    data: offset,
                    opacity,
                    extent,
                    active,
                    ..
                }) = sessions.next()
                {
                    if child.is_none() {
                        y = group_end - shift + offset;
                        shift = offset;
                    }
                    let top = y;
                    if active && child.is_none() && key == self.current {
                        selected = Some(top);
                    }
                    let below = branch_top + top >= viewport.end || top >= height;
                    if below && shift == 0. && !matches!(self.drag, Some(Drag::Sidebar(_))) {
                        break;
                    }
                    if let Some(id) = child {
                        y += child_height * extent;
                        if !below && active && expanded && branch_top + y > viewport.start {
                            let has_next = sessions
                                .as_slice()
                                .iter()
                                .find(|s| s.active)
                                .is_some_and(|s| s.key.0 == key && s.key.1.is_some());
                            rows = rows.child(
                                self.agent_tree_row(key, id, has_next, w, cx)
                                    .absolute()
                                    .top(px(top))
                                    .w_full()
                                    .opacity(opacity)
                                    .h(px(child_height)),
                            );
                        }
                        continue;
                    }
                    let row_height = bot::height(row_height, frame.bot == Some(key));
                    y += row_height * extent;
                    let children = sessions
                        .as_slice()
                        .iter()
                        .take_while(|s| s.key.0 == key && s.key.1.is_some())
                        .map(|s| s.extent)
                        .sum();
                    group_end = y + agent_group_height(children, row_height, child_height);
                    if below || branch_top + group_end <= viewport.start {
                        continue;
                    }
                    let a = effects::fade(("selected-row", key), self.current == key, 160., w, cx);
                    if a > 0. {
                        let height = (group_end - top - 1.).max(0.);
                        let fill = rgb(colors.active).opacity(a * opacity);
                        let background = if height > y - top {
                            linear_gradient(
                                180.,
                                linear_color_stop(fill, (y - top) / height),
                                linear_color_stop(fill.opacity(0.), 1.),
                            )
                        } else {
                            fill.into()
                        };
                        rows = rows.child(
                            div()
                                .absolute()
                                .top(px(top))
                                .w_full()
                                .h(px(height))
                                .rounded(px(radius.md.into()))
                                .bg(background),
                        );
                    }
                    if branch_top + y <= viewport.start {
                        continue;
                    }
                    // Only painted rows need a title snapshot for their exit animation.
                    let title = w.with_global_id(("tree-title", key).into(), |id, w| {
                        w.with_element_state(id, |previous: Option<SharedString>, _| {
                            let title = if active {
                                self.title(key).into()
                            } else {
                                previous.unwrap_or_default()
                            };
                            (title.clone(), title)
                        })
                    });
                    if !active || !expanded {
                        rows = rows.child(
                            div()
                                .absolute()
                                .top(px(top))
                                .w_full()
                                .opacity(opacity)
                                .overflow_hidden()
                                .h(px(row_height * extent))
                                .child(
                                    row()
                                        .h(px(row_height - 1.))
                                        .pl(px(33.))
                                        .text_color(rgb(colors.text_secondary))
                                        .child(div().truncate().child(title)),
                                ),
                        );
                        continue;
                    }
                    let c = &self.chats[&key];
                    let (session, over) = interactive(("session", key), w, cx);
                    let (state, elapsed) = self.row_status(c);
                    let ink = if state == Status::Unread {
                        colors.text
                    } else {
                        colors.text_secondary
                    };
                    let is_candidate = candidate == Some(key);
                    let bg = if is_candidate {
                        rgb(colors.accent).opacity(0.16)
                    } else {
                        rgb(colors.hover).opacity(NAV_HOVER * over * (1. - a))
                    };
                    if let Some(profile) = self.bot_profile(key) {
                        rows = rows.child(
                            self.bot_row(session, key, profile, bg, w, cx)
                                .absolute()
                                .top(px(top))
                                .w_full()
                                .h(px(row_height - 1.))
                                .opacity(opacity),
                        );
                        continue;
                    }
                    let count = c.session.info.worktree_count;
                    let badge = effects::presence(
                        ("worktree-count", key),
                        (count != 0).then_some(count),
                        150.,
                        w,
                        cx,
                    );
                    let elapsed = elapsed.filter(|_| badge.is_none());
                    let row_action = self.row_action(key);
                    let marked = self.reminded(c);
                    let show_reminder = over > 0.;
                    let action_opacity = if row_action.is_some() { over } else { 0. };
                    let action_width = if elapsed.is_some() {
                        px(48.)
                    } else {
                        SIDEBAR_TOOL_SIZE
                    };
                    let mut action = row()
                        .relative()
                        .flex_shrink_0()
                        .justify_end()
                        .w(action_width)
                        .h_full();
                    if let Some((n, visible, _)) = badge {
                        action = action
                            .w_auto()
                            .min_w(SIDEBAR_TOOL_SIZE)
                            .child(worktree_label(
                                format!("count:{key}"),
                                n.to_string(),
                                true,
                                visible * (1. - action_opacity),
                                w,
                                cx,
                            ));
                    } else if let Some(seconds) = elapsed {
                        action = action.w_auto().min_w(px(48.)).child(
                            div()
                                .mr(px(5.))
                                .font(mono_font(cx))
                                .text_size(mono(cx, 11.))
                                .text_color(rgb(colors.text_muted))
                                .opacity(1. - action_opacity)
                                .child(elapsed_label(seconds)),
                        );
                    }
                    if let Some(op) = row_action
                        && action_opacity > 0.
                    {
                        use crate::desktop::RowAction;
                        let (icon, label, ink) = match op {
                            RowAction::ForceEnd => (
                                Glyph::Square,
                                tr("强制结束会话任务…", "Force End session work…"),
                                colors.error,
                            ),
                            RowAction::Stop => (
                                Glyph::Square,
                                tr(
                                    "中断主代理和所有子代理，取消排队消息",
                                    "Interrupt all agents and cancel queued messages",
                                ),
                                colors.warning,
                            ),
                            RowAction::Hide => (
                                Glyph::Minus,
                                tr(
                                    "隐藏会话，可通过搜索找回",
                                    "Hide conversation; find it again with search",
                                ),
                                colors.text,
                            ),
                            RowAction::Delete => (
                                Glyph::Trash,
                                tr(
                                    "立即删除临时会话及工作区（不可撤销）",
                                    "Permanently delete session and workspace now",
                                ),
                                colors.error,
                            ),
                        };
                        let gap = px(2.);
                        let tools = row()
                            .absolute()
                            .right_0()
                            .h_full()
                            .gap(gap)
                            .opacity(action_opacity);
                        let tools = if show_reminder {
                            action = action.min_w(action_width.max(SIDEBAR_TOOL_SIZE * 2. + gap));
                            tools.child(sidebar::reminder_button(key, marked, w, cx))
                        } else {
                            tools
                        };
                        action = action.child(
                            tools.child(
                                sidebar_tool_with_hover(w, cx, ("settle", key), icon, label, ink)
                                    .disabled(op == RowAction::Stop && c.session.stopping)
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(click(cx, move |s, w, cx| {
                                        s.run_row_action(key, op, w, cx)
                                    })),
                            ),
                        );
                    }
                    let leading = if marked {
                        sidebar::reminder_badge(cx).into_any_element()
                    } else {
                        status(("tree-status", key), state, drafted(c, cx), w, cx)
                            .into_any_element()
                    };
                    let trailing = row()
                        .h_full()
                        .flex_shrink_0()
                        .gap(px(2.))
                        .when(show_reminder && row_action.is_none(), |r| {
                            r.child(sidebar::reminder_button(key, marked, w, cx).opacity(over))
                        })
                        .child(action);
                    rows = rows.child(
                        session
                            .absolute()
                            .top(px(top))
                            .w_full()
                            .h(px(row_height - 1.))
                            .opacity(opacity)
                            .pl(px(10.))
                            .pr(PROJECT_INSET)
                            .gap(px(9.))
                            .flex_shrink_0()
                            .rounded(px(radius.md.into()))
                            .cursor_pointer()
                            .text_color(mix(ink, colors.text, a))
                            .bg(bg)
                            .when(is_candidate, |row| row.text_color(rgb(colors.accent)))
                            .child(leading)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(self.animated_title(key, title, w)),
                            )
                            .child(trailing)
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |s, _, w, cx| {
                                    cx.stop_propagation();
                                    s.session_context(key, w, cx);
                                }),
                            )
                            .map(|row| Source::Session(key).bind(row, !filtered, cx)),
                    );
                }
                if frame.footer
                    && expanded
                    && let ProjectKey::Remote(_) = &project.key
                {
                    let top = height / reveal - row_height;
                    if branch_top + top < viewport.end
                        && branch_top + top + row_height > viewport.start
                    {
                        rows = rows.child(
                            self.remote_footer(&self.devices.data.projects[project.data], w, cx)
                                .absolute()
                                .top(px(top))
                                .w_full(),
                        );
                    }
                }
                rows = w.with_element_namespace(scope, |w| {
                    marker(rows, 0, selected.filter(|_| expanded), w, cx)
                });
            }
            let guide = row()
                .w(px(CHEVRON))
                .h_full()
                .flex_shrink_0()
                .justify_center()
                .child(div().w(px(1.)).h_full().bg(rgb(colors.border)));
            let branch = row()
                .h(px(height))
                .overflow_hidden()
                .pl(PROJECT_INSET)
                .gap(px(6.))
                .child(guide)
                .child(rows);
            list = list.child(group.child(branch));
        }
        self.branches.watch_remote(mounted, &self.commands, w, cx);
        self.branches.watch(visible, w, cx);
        list
    }
    fn header(&mut self, d: &Dock, width: f32, w: &mut Window, cx: &mut Cx) -> Div {
        let colors = crate::theme::colors(cx);
        let radius = crate::theme::radius(cx);
        let id = d.id;
        let key = d.active;
        let observer = self.chats.get(&key).filter(|c| c.session.observing());
        let read_only = observer.map(|c| {
            if c.remote.is_some() && width >= 480. {
                tr("远程 · 只读", "Remote · Read-only")
            } else {
                tr("只读", "Read-only")
            }
        });
        let handle = self.tab_scroll.entry(id).or_default().clone();
        let reveal = w.with_global_id(("tab-reveal", id).into(), |element, w| {
            w.with_element_state(element, |previous, _| {
                let layout = (
                    key,
                    width,
                    d.tabs.len(),
                    read_only,
                    self.layout.maximized() == Some(id),
                );
                (previous != Some(layout), layout)
            })
        });
        let selected = (key != 0 || d.tabs.len() > 1).then_some(key);
        let highlights = crate::motion::SlidingHighlights::new(("tab-highlights", id), selected, w);
        let mut list = row()
            .id(("tabs", id))
            .min_w_0()
            .gap(px(3.))
            .overflow_x_scroll()
            .track_scroll(&handle);
        for (index, &k) in d.tabs.iter().enumerate() {
            let opening = matches!(
                &self.drag,
                Some(Drag::Tabs {
                    target: Some(DropTarget { dock: Some(dest), zone: Zone::Insert(i), .. }),
                    ..
                }) if *dest == id && *i == index
            );
            let gap = self
                .spacing
                .entry(k)
                .or_insert_with(|| Transition::new(0.))
                .sample(if opening { 12. } else { 0. }, 130., !cx.reduce_motion(), w);
            let mut tab = highlights
                .item(k, row().id(("tab", k)))
                .ml(px(gap))
                .cursor(CursorStyle::Arrow)
                .flex_shrink_0()
                .h(px(33.))
                .rounded(px(radius.md.into()))
                .gap(px(7.))
                .pl(px(10.))
                .pr(px(6.))
                .text_color(rgb(if k == key {
                    colors.text
                } else {
                    colors.text_secondary
                }));
            if self
                .navigation
                .as_ref()
                .is_some_and(|p| p.track == Track::Tabs(id) && p.key == k)
            {
                tab = tab
                    .bg(rgb(colors.accent).opacity(0.16))
                    .text_color(rgb(colors.accent));
            }
            if k == 0 {
                tab = tab.px(px(8.)).child(images::brand_mark(18., w, cx));
            } else {
                let (close, t) = interactive(("close-tab", k), w, cx);
                let mark = if let Some(profile) = self.bot_profile(k) {
                    self.bot_tab(k, profile, w, cx)
                } else if let Some(chat) = self.chats.get(&k) {
                    status(
                        ("tab-status", k),
                        self.row_status(chat).0,
                        drafted(chat, cx),
                        w,
                        cx,
                    )
                    .into_any_element()
                } else {
                    glyph(Glyph::Terminal, 15.)
                        .text_color(rgb(colors.accent))
                        .into_any_element()
                };
                if let Some(workspace) = self.remote_workspace(k)
                    && let Some(project) = self
                        .devices
                        .data
                        .projects
                        .iter()
                        .find(|p| &p.key == workspace)
                {
                    tab = tab.child(glyph(Glyph::Globe, 12.)).tooltip(
                        e_native_ui::components::tooltip(format!(
                            "{} · {}",
                            project.host,
                            project.path.as_deref().unwrap_or(&project.label)
                        )),
                    );
                }
                tab = tab
                    .child(mark)
                    .child(div().max_w(px(170.)).truncate().child(self.animated_title(
                        k,
                        self.title(k).into(),
                        w,
                    )))
                    .child(
                        close
                            .size(px(19.))
                            .justify_center()
                            .rounded(px(radius.sm.into()))
                            .cursor_pointer()
                            .text_color(mix(colors.text_muted, colors.text, t))
                            .bg(rgb(colors.hover).opacity(t))
                            .child(glyph(Glyph::Close, 12.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(click(cx, move |s, w, cx| s.request_close(k, w, cx))),
                    );
            }
            let tab = tab
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        s.tab_context(id, k, w, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                        s.begin_tabs(id, Some(k), e, cx)
                    }),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |s, _, w, cx| {
                        s.request_close(k, w, cx);
                        cx.notify();
                    }),
                );
            if k == key && (reveal || self.tab_motion.opening(k)) {
                handle.scroll_to_item(index);
            }
            list = list.child(self.tab_motion.slot(d, index, tab, cx));
        }
        let mut bar = row()
            .relative()
            .child(highlights.paint(
                rgb(colors.hover).opacity(NAV_HOVER),
                rgb(colors.active),
                px(radius.md.into()),
                Some(handle),
                self.drag.is_none() && !self.tab_motion.opening(key),
            ))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, _, w, cx| {
                    cx.stop_propagation();
                    s.strip_context(id, w, cx);
                }),
            )
            .h(px(51.))
            .pl(px(9.))
            .pr(action_inset(radius))
            .gap(px(5.))
            .flex_shrink_0()
            .child(list);
        let terminal = self
            .panels
            .get(&key)
            .is_some_and(|panel| panel.as_terminal().is_some());
        if key != 0 {
            bar = bar.child(
                tool(
                    w,
                    cx,
                    ("new-tab", id),
                    Glyph::Plus,
                    if terminal {
                        tr("新建 Dock 终端", "New dock terminal")
                    } else {
                        tr("新建会话", "New conversation")
                    },
                )
                .on_click(click(cx, move |s, w, cx| {
                    if terminal {
                        s.new_terminal(crate::desktop::PanelPlace::Dock, w, cx);
                    } else if let Some(workspace) = s.remote_workspace(key).cloned() {
                        s.new_remote(&workspace, Some(id), w, cx);
                    } else if let Some(chat) = s.chats.get(&key) {
                        s.create(chat.session.info.cwd.clone(), Some(id), w, cx)
                    }
                })),
            );
        }
        let space = div().flex_1();
        #[cfg(target_os = "linux")]
        let space = linux_chrome::drag_space(space.h_full(), ("tab-drag", id), w, cx);
        bar = bar.child(space);
        if let Some(label) = read_only {
            bar = bar.child(
                row()
                    .id(("read-only", key))
                    .aria_label(label)
                    .when(width < 320., |row| {
                        row.tooltip(e_native_ui::components::tooltip(label))
                    })
                    .flex_shrink_0()
                    .gap(px(5.))
                    .mr(px(5.))
                    .text_size(type_size(12.))
                    .text_color(rgb(colors.text_secondary))
                    .child(glyph(Glyph::Eye, 14.))
                    .when(width >= 320., |row| row.child(label)),
            );
        }
        if self.layout.maximized() == Some(id) {
            let restore = click(cx, move |s, _, _| s.layout.toggle_max(id));
            let label = tr("还原 Dock", "Restore dock");
            bar = if key == 0 {
                bar.child(
                    sidebar_tool(w, cx, ("restore", id), Glyph::Minimize, label).on_click(restore),
                )
            } else {
                bar.child(tool(w, cx, ("restore", id), Glyph::Minimize, label).on_click(restore))
            };
        }
        if key == 0 {
            bar = bar.child(
                sidebar_tool(
                    w,
                    cx,
                    ("side", id),
                    Glyph::PanelLeft,
                    tr("切换项目栏", "Toggle projects"),
                )
                .on_click(click(cx, |s, w, cx| s.sidebar(w, cx))),
            );
        } else if terminal {
            bar = bar.child(
                tool(
                    w,
                    cx,
                    ("return-terminal", key),
                    Glyph::PanelLeft,
                    tr("移至会话…", "Move terminal to conversation…"),
                )
                .disabled(self.panel_target().is_none())
                .on_click(click(cx, move |s, w, cx| {
                    s.popup(Menu::ReturnPanel(key), w, cx)
                })),
            );
        } else {
            if self
                .chats
                .get(&key)
                .is_some_and(|chat| chat.remote.is_none())
            {
                bar = bar.child(
                    tool(
                        w,
                        cx,
                        ("session-statistics", id),
                        Glyph::ChartNoAxesColumn,
                        tr("会话使用统计", "Conversation usage statistics"),
                    )
                    .on_click(click(cx, move |s, w, cx| {
                        s.open_statistics(Some(key), w, cx)
                    })),
                );
            }
            bar = bar.child(
                tool(
                    w,
                    cx,
                    ("preview", id),
                    Glyph::PanelRight,
                    format!(
                        "{}  {}",
                        tr("切换预览", "Toggle preview"),
                        self.shortcuts
                            .hint(e_frontend::key_mapping::Action::TogglePreview)
                    ),
                )
                .on_click(click(cx, move |s, w, cx| s.toggle_panel_area(key, w, cx))),
            );
        }
        let more = click(cx, move |s, w, cx| s.popup(Menu::Dock(id), w, cx));
        let label = tr("Dock 选项", "Dock options");
        if key == 0 {
            bar.child(sidebar_tool(w, cx, ("more", id), Glyph::Ellipsis, label).on_click(more))
        } else {
            bar.child(tool(w, cx, ("more", id), Glyph::Ellipsis, label).on_click(more))
        }
    }
}
impl Render for Desktop {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        self.resolve_bot_projects(cx);
        self.sync_assignment_input(cx);
        self.retire_viewer(w, cx);
        self.message_clock.begin_frame(cx);
        self.picker_buttons.clear();
        self.card_images
            .begin_frame(self.attachment_style.thumbnails);
        let colors = crate::theme::colors(cx);
        zone!("Desktop.Render");
        self.tick_paging(w, cx);
        #[cfg(target_os = "linux")]
        linux_chrome::sync_background(w);
        let client = client_bounds(w);
        let size = client.size;
        let hint_height = self.key_hint_height(w);
        let top = TITLE_HEIGHT;
        let area = Rect {
            x: f32::from(client.origin.x) + WORKSPACE_INSET,
            y: f32::from(client.origin.y) + top,
            w: (f32::from(size.width) - WORKSPACE_INSET * 2.).max(1.),
            h: (f32::from(size.height - hint_height) - top - WORKSPACE_INSET).max(1.),
        };
        let animate = !cx.reduce_motion() && self.drag.is_none() && area == self.viewport;
        self.viewport = area;
        self.tab_motion
            .tick(self.drag.is_none() && !cx.reduce_motion(), w);
        let searching = !self.search.read(cx).value().trim().is_empty();
        let working = self.chats.values().any(|c| {
            c.session
                .children
                .iter()
                .any(|child| !child.task.returning())
                || ((c.session.settled.is_none() || searching)
                    && self.row_status(c).0.session_working())
        }) || self.bots.live.keys().any(|id| {
            self.activity
                .get(None, id)
                .is_some_and(|v| v.state().timed())
        });
        if working && self.elapsed_tick.is_none() {
            let mut interval = Duration::from_secs(1);
            for dock in self.layout.docks().iter().filter(|d| d.folded.is_none()) {
                let Some(c) = self.chats.get(&dock.active) else {
                    continue;
                };
                if c.transcript.timing_tools && c.session.status == Status::Working {
                    interval = interval.min(Duration::from_millis(100));
                }
                if !cx.reduce_motion()
                    && c.session.children.iter().any(|child| {
                        !child.waiting && !child.task.returning() && child.task.command
                    })
                {
                    interval = interval.min(conversation::command_cursor().1);
                }
            }
            self.elapsed_tick = Some(cx.spawn(async move |view, cx| {
                cx.background_executor().timer(interval).await;
                let _ = view.update(cx, |s, cx| {
                    s.elapsed_tick = None;
                    cx.notify();
                });
            }));
        }
        let painted_owner = self.selection_owner.filter(|_| self.selecting_text);
        let on_move = cx.listener(move |s, e: &MouseMoveEvent, w, cx| {
            if s.selecting_text {
                if e.pressed_button != Some(MouseButton::Left) {
                    s.finish_selection(w, cx);
                } else if painted_owner != s.selection_owner {
                    // Do not resolve a drag against the previous frame's mixed panes.
                    cx.stop_propagation();
                }
            }
            s.drag_to(e.position, cx);
        });
        let on_release = cx.listener(|s, e: &MouseUpEvent, w, cx| {
            let was_selecting = s.selecting_text;
            s.finish_selection(w, cx);
            if was_selecting && s.drag.is_none() {
                s.citations.pending_selection = Some(e.position);
            }
            if matches!(s.drag, Some(Drag::Sidebar(_) | Drag::Thumb(_))) {
                s.release(e, w, cx);
                cx.stop_propagation();
            }
        });
        let remember_focus = cx.listener(Self::remember_context_focus);
        let wheel = cx.listener(|s, e: &ScrollEvent, w, cx| {
            if s.devices.reviewing() {
                return;
            }
            if !s.citations.peek_at(e.position) && s.citations.dismiss() {
                cx.notify();
            }
            s.paging = None;
            if s.viewer.is_none() && e.modifiers.secondary(cx) {
                s.zoom_wheel(e, w, cx);
            }
        });
        let root = div()
            .id("desktop")
            .track_focus(&self.focus)
            // Let child controls take focus, but don't let the root undo picker dismissal.
            .when(
                matches!(self.menu, Some((Menu::Models(_) | Menu::Effort(_), _))),
                |root| root.on_any_mouse_down(|_, w, _| w.prevent_default()),
            )
            .when(
                matches!(self.menu, Some((Menu::Models(_) | Menu::Settings, _)))
                    || self.bot_picking().is_some(),
                |root| root.key_context("DesktopPicker"),
            )
            .relative()
            .size_full()
            .overflow_hidden()
            // On Linux GPUI's decorated root already paints the themed, rounded surface.
            .when(!cfg!(target_os = "linux"), |root| {
                root.bg(rgb(colors.background))
            })
            .text_color(rgb(colors.text))
            .font(typography::regular_font(cx))
            .text_size(type_size(13.))
            .child(self.titlebar(w, cx))
            .capture_any_mouse_down(cx.listener(|s, e: &MouseDownEvent, _, cx| {
                if s.devices.reviewing() {
                    return;
                }
                if s.citations.press(e.position) {
                    cx.notify();
                }
                s.paging = None;
                if let Some(chat) = s.chats.get_mut(&s.current) {
                    chat.composer.input_history.navigation = Default::default();
                }
                if s.navigation.take().is_some() {
                    cx.notify();
                }
            }))
            .capture_key_up(cx.listener(|s, e: &KeyUpEvent, w, cx| {
                if e.keystroke.key == "space" {
                    s.voice_space_up(w, cx);
                }
                s.pressed.remove(&e.keystroke.key);
                #[cfg(target_os = "macos")]
                if e.keystroke.modifiers.platform {
                    s.pressed.remove(&format!("cmd-{}", e.keystroke.key));
                }
            }))
            .capture_key_down(cx.listener(|s, e, w, cx| {
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                if s.composing(w, cx) {
                    return;
                }
                if !s.devices.open() && !w.default_prevented() {
                    if s.active_menu() != Some(Menu::UsageStatistics)
                        && s.context_menu.is_none()
                        && s.voice_key(e, w, cx)
                    {
                        w.prevent_default();
                        cx.stop_propagation();
                        cx.notify();
                    } else {
                        s.key_down(e, w, cx);
                    }
                }
            }))
            // An occluding Preview can hide the root hitbox mid-drag.
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, w, _| {
                        #[cfg(feature = "tracy")]
                        crate::profile::switch::paint();
                        w.on_mouse_event(move |e: &MouseDownEvent, phase, w, cx| {
                            if phase.capture() {
                                remember_focus(e, w, cx);
                            }
                        });
                        w.on_mouse_event(move |e: &ScrollEvent, phase, w, cx| {
                            if phase == DispatchPhase::Capture {
                                wheel(e, w, cx);
                            }
                        });
                        w.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
                            if phase.capture() && e.button == MouseButton::Left {
                                on_release(e, w, cx);
                            }
                        });
                        w.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                            if phase == DispatchPhase::Capture {
                                on_move(e, w, cx);
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release));
        // Dock geometry and pointer events share window coordinates, not frame coordinates.
        #[cfg(target_os = "linux")]
        let (frame, root) = (
            root,
            div()
                .id("workspace")
                .absolute()
                .left(-client.origin.x)
                .top(-client.origin.y)
                .w(w.viewport_size().width)
                .h(w.viewport_size().height),
        );
        let mut root = root;
        let geo = self.layout.geometry(area);
        let mut feedback_deadline = None;
        for (id, rect) in &geo.docks {
            if let Some(d) = self.layout.dock(*id)
                && d.folded.is_none()
                && let Some(chat) = self.chats.get_mut(&d.active)
            {
                chat.panels.resize(rect.w);
                // Clear before painting any sidebar or tab, even when it precedes the chat.
                if w.is_window_active() && chat.remote.is_none() && !chat.panels_full() {
                    let id = &chat.session.info.id;
                    if chat.transcript.index.view != 0
                        && let Some(unread) = self.bot_unread.get_mut(id)
                    {
                        unread.count = 0;
                    }
                    if chat.session.status == Status::Unread
                        && self.bots.profiles.iter().any(|p| &p.id == id)
                    {
                        chat.session.status = Status::Idle;
                    }
                }
                if let Some(feedback) = &chat.composer.feedback {
                    if !feedback.active(Instant::now()) {
                        chat.set_feedback(None);
                    } else if let Some(due) = feedback.expires {
                        feedback_deadline =
                            Some(feedback_deadline.map_or(due, |old: Instant| old.min(due)));
                    }
                }
            }
        }
        self.repair_terminal_focus(w, cx);
        let visible = |key| {
            geo.docks.iter().any(|(id, _)| {
                self.layout
                    .dock(*id)
                    .is_some_and(|dock| dock.active == key && dock.folded.is_none())
            })
        };
        self.composer_activity.sync(
            |key| {
                visible(key)
                    && self
                        .chats
                        .get(&key)
                        .is_some_and(|c| c.input_editor().is_some())
            },
            self.menu.and_then(|(menu, _)| menu.picker_key()),
            cx,
        );
        for (&key, chat) in &mut self.chats {
            if (chat.motion.width.is_some() || chat.motion.flight.is_some()) && !visible(key) {
                chat.motion.flight = None;
                chat.motion.width = None;
            }
        }
        self.tab_scroll
            .retain(|id, _| self.layout.dock(*id).is_some());
        self.bounds
            .retain(|id, _| geo.docks.iter().any(|(i, _)| i == id));
        if !visible(0) {
            self.branches.invalidate();
            self.usage.stop_reset_wake();
        }
        const DOCK_MOTION_MS: f32 = 210.;
        let align_left =
            self.align_chat_with_sidebar && self.layout.single_column_beside_projects();
        let mut corners = Vec::with_capacity(geo.docks.len());
        #[cfg(target_os = "linux")]
        let caption = linux_chrome::caption_dock(&geo.docks, &self.layout, w);
        for (id, goal) in geo.docks {
            let d = self.layout.dock(id).unwrap().clone();
            let rect = self
                .bounds
                .entry(id)
                .or_insert_with(|| Transition::new(goal))
                .sample(goal, DOCK_MOTION_MS, animate, w);
            if let Some(edge) = d.folded {
                root = root.child(self.folded(id, edge, goal, w, cx));
                continue;
            }
            corners.push((id, rect));
            let key = d.active;
            #[cfg(target_os = "linux")]
            let head = if caption == Some(id) {
                let (controls, width) = linux_chrome::controls(w, cx);
                self.header(&d, rect.w - width, w, cx).child(controls)
            } else {
                self.header(&d, rect.w, w, cx)
            };
            #[cfg(not(target_os = "linux"))]
            let head = self.header(&d, rect.w, w, cx);
            let sidebar_hover =
                (key == 0).then(|| effects::hover_state(&("sidebar-actions", id).into(), w));
            let body = if let Some((hovered, _)) = &sidebar_hover {
                self.explorer(rect.w, *hovered, w, cx)
            } else if let Some(panel) = self.panels.get(&key) {
                Self::terminal_body(key, panel, cx)
            } else {
                // Interpolate pixels alongside the dock. Multiplying a moving gutter by
                // a moving percentage can reverse the column mid-slide.
                let shift = e_native_ui::components::motion::scalar_when(
                    ("chat-column-shift", id),
                    if align_left {
                        (goal.w - CHAT_MAX).max(0.) * 0.5
                    } else {
                        0.
                    },
                    DOCK_MOTION_MS,
                    animate,
                    w,
                    cx,
                );
                self.conversation(key, rect, shift, w, cx)
            };
            root = root.child(
                place(rect)
                    .id(("dock", id))
                    .when_some(sidebar_hover, |dock, (_, change)| dock.on_hover(change))
                    .flex()
                    .flex_col()
                    .dock(cx)
                    .overflow_hidden()
                    .child(head)
                    .child(body)
                    .capture_any_mouse_down(cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                        if e.button == MouseButton::Right || s.context_menu.is_some() {
                            return;
                        }
                        s.preview_focus = None;
                        if s.layout.focused() != id {
                            w.focus(&s.focus, cx);
                            s.layout.focus(id);
                            s.sync_current();
                            cx.notify();
                        }
                    })),
            );
        }
        for grip in geo.grips {
            root = root.child(self.split_bar(grip, w, cx));
        }
        // The arc overlaps the splitter by a few pixels and owns that hit area.
        for (id, rect) in corners {
            root = root.child(self.corner_handle(id, rect, w, cx));
        }
        #[cfg(target_os = "macos")]
        {
            root = self.native_menu_actions(root, w, cx);
        }
        #[cfg(target_os = "linux")]
        let mut root = frame.child(self.paint_drag(root, w, !cx.reduce_motion(), cx));
        if self.show_key_hints {
            root = root.child(self.key_hints(hint_height, w, cx));
        }
        #[cfg(not(target_os = "linux"))]
        {
            root = self.paint_drag(root, w, !cx.reduce_motion(), cx);
        }
        let settings = matches!(self.menu, Some((Menu::Settings, _)));
        let page = self.menu_index;
        let mut progress = 0.;
        if let Some((page, t, active)) =
            effects::presence("settings-modal", settings.then_some(page), 150., w, cx)
        {
            progress = t;
            if !active {
                root = root.child(self.settings_exit(page, t, w, cx));
            }
        }
        root = root.children(self.project_history_overlay(w, cx));
        match self.menu {
            Some((Menu::History(_), _)) => {}
            Some((menu, point)) => root = root.child(self.overlay(menu, point, progress, w, cx)),
            None => root = root.children(self.completion_overlay(w, cx)),
        }
        if let Some(overlay) = self.attachment_overlay(w, cx) {
            root = root.child(overlay);
        }
        root = root.children(self.citation_overlays(w, cx));
        if let Some(overlay) = self.image_overlay(w, cx) {
            root = root.child(overlay);
        }
        if self.viewer.is_none() {
            root = root.child(crate::content::links::overlay(w, cx));
        }
        root = root.children(self.device_panel(w, cx));
        root = root.child(self.toast_stack(feedback_deadline, w, cx));
        if let Some(review) = self.visitor_review(w, cx) {
            return root.child(review);
        }
        if let Some(menu) = self.context_overlay(w, cx) {
            return root.child(menu);
        }
        if self.viewer.is_some() || self.devices.open() {
            return root;
        }
        root.child(grab::cursor(
            matches!(
                self.drag,
                Some(Drag::Tabs { tab: None, .. } | Drag::Tabs { at: Some(_), .. })
            ),
            self.drag.is_none() && self.menu.is_none(),
        ))
    }
}
