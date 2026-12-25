use super::browser::{Browser, Composition, Environment, Layout, MOUSE_MOVE, Page};
use ::windows::Win32::Foundation::HWND;
use ::windows::core::Interface;
use e_native_ui::components::copy::CopyText;
use e_runtime::component_theme::ComponentTheme;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use yummy_gpui::kit::{prelude::FluentBuilder, *};

const MAX_LIVE_WEBVIEWS: usize = 4;
const MAX_INACTIVE_ENTRIES: usize = 16;

pub(super) struct Wake {
    cx: AsyncWindowContext,
    pending: Cell<bool>,
}

impl Wake {
    pub fn refresh(self: &Rc<Self>) {
        if self.pending.replace(true) {
            return;
        }
        let wake = self.clone();
        self.cx
            .spawn(async move |cx| {
                wake.pending.set(false);
                let _ = cx.update(|window, _| window.refresh());
            })
            .detach();
    }
}

#[derive(Default)]
enum Availability {
    #[default]
    Cold,
    Starting,
    Ready(Rc<Environment>),
    Unavailable,
}

#[derive(Default)]
struct Pool {
    environment: Rc<RefCell<Availability>>,
    windows: HashMap<WindowId, Rc<WindowPool>>,
}
impl Global for Pool {}

struct WindowPool {
    environment: Rc<RefCell<Availability>>,
    hwnd: HWND,
    composition: RefCell<Option<Rc<Composition>>>,
    unavailable: Cell<bool>,
    wake: Rc<Wake>,
    entries: RefCell<Vec<Rc<Entry>>>,
    frame: Cell<u64>,
    queued: Cell<bool>,
}

struct Entry {
    key: GlobalElementId,
    source: SharedString,
    page: RefCell<Rc<Page>>,
    source_mode: Cell<bool>,
    hover: Cell<bool>,
    copied: Cell<bool>,
    browser: RefCell<Option<Browser>>,
    creating: Cell<bool>,
    failed: Cell<bool>,
    theme: RefCell<Option<Rc<ComponentTheme>>>,
    seen: Cell<Option<(u64, Layout)>>,
    covered: Cell<bool>,
    image: RefCell<Option<Arc<RenderImage>>>,
    capture: Cell<Option<Instant>>,
    capturing: Cell<Option<u64>>,
    capture_timer: Cell<bool>,
    revision: Cell<u64>,
    pressed: Cell<Option<MouseButton>>,
}

impl Entry {
    fn new(key: GlobalElementId, source: SharedString) -> Self {
        Self {
            key,
            source,
            page: RefCell::default(),
            source_mode: Cell::default(),
            hover: Cell::default(),
            copied: Cell::default(),
            browser: RefCell::default(),
            creating: Cell::default(),
            failed: Cell::default(),
            theme: RefCell::default(),
            seen: Cell::default(),
            covered: Cell::default(),
            image: RefCell::default(),
            capture: Cell::default(),
            capturing: Cell::default(),
            capture_timer: Cell::default(),
            revision: Cell::default(),
            pressed: Cell::default(),
        }
    }

    fn live_or_pending(&self) -> bool {
        self.creating.get() || self.browser.borrow().is_some()
    }

    fn visible(&self, frame: u64) -> Option<Layout> {
        self.seen
            .get()
            .filter(|(last, _)| *last == frame)
            .map(|(_, layout)| layout)
    }

    fn detach(&self) {
        self.pressed.set(None);
        if let Some(browser) = self.browser.borrow().as_ref() {
            let _ = browser.attach(false);
        }
    }

    fn invalidate(self: &Rc<Self>, delay: Duration, wake: &Rc<Wake>) {
        self.revision.set(self.revision.get().wrapping_add(1));
        self.capture.set(Some(Instant::now() + delay));
        self.wake_after(delay, wake);
    }

    fn wake_after(self: &Rc<Self>, delay: Duration, wake: &Rc<Wake>) {
        if self.capture_timer.replace(true) {
            return;
        }
        let entry = Rc::downgrade(self);
        wake.cx
            .spawn(async move |cx| {
                cx.background_executor().timer(delay).await;
                if let Some(entry) = entry.upgrade() {
                    entry.capture_timer.set(false);
                    if entry.capture.get().is_some() {
                        let _ = cx.update(|window, _| window.refresh());
                    }
                }
            })
            .detach();
    }

    fn drop_image(&self, window: &mut Window) {
        if let Some(image) = self.image.take() {
            let _ = window.drop_image(image);
        }
    }

    fn snapshot(self: &Rc<Self>, browser: &Browser, wake: &Rc<Wake>) {
        if self.capturing.get().is_some() {
            return;
        }
        let Some(due) = self.capture.get() else {
            return;
        };
        if let Some(delay) = due.checked_duration_since(Instant::now()) {
            // The first timer can fire before a newer invalidation's due time.
            self.wake_after(delay, wake);
            return;
        }
        self.capture.set(None);
        let revision = self.revision.get();
        self.capturing.set(Some(revision));
        let entry = Rc::downgrade(self);
        let cx = wake.cx.clone();
        if browser
            .capture(move |data| {
                cx.spawn(async move |cx| {
                    let frame = if let Some(data) = data {
                        cx.background_executor()
                            .spawn(async move {
                                let mut pixels = image::load_from_memory_with_format(
                                    &data,
                                    image::ImageFormat::Png,
                                )
                                .ok()?
                                .into_rgba8();
                                for p in pixels.pixels_mut() {
                                    p.0.swap(0, 2);
                                }
                                Some(image::Frame::new(pixels))
                            })
                            .await
                    } else {
                        None
                    };
                    if let Some(entry) = entry.upgrade()
                        && entry.capturing.get() == Some(revision)
                    {
                        entry.capturing.set(None);
                        let _ = cx.update(|window, _| {
                            if let Some(frame) = frame
                                && entry.revision.get() == revision
                            {
                                entry.drop_image(window);
                                entry
                                    .image
                                    .replace(Some(Arc::new(RenderImage::new(vec![frame]))));
                            }
                            window.refresh();
                        });
                    }
                })
                .detach();
            })
            .is_err()
        {
            self.capturing.set(None);
        }
    }
}

pub(crate) fn begin_frame(window: &mut Window, cx: &mut App) {
    if let Some(pool) = cx
        .try_global::<Pool>()
        .and_then(|pool| pool.windows.get(&Window::window_handle(window).window_id()))
        .cloned()
    {
        pool.begin(window, cx);
    }
}

fn window_pool(window: &mut Window, cx: &mut App) -> Option<Rc<WindowPool>> {
    let id = Window::window_handle(window).window_id();
    if let Some(pool) = cx
        .try_global::<Pool>()
        .and_then(|pool| pool.windows.get(&id))
        .cloned()
    {
        pool.begin(window, cx);
        return Some(pool);
    }
    let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    let wake = Rc::new(Wake {
        cx: window.to_async(cx),
        pending: Cell::default(),
    });
    let first = !cx.has_global::<Pool>();
    let global = cx.default_global::<Pool>();
    let environment = global.environment.clone();
    let pool = global
        .windows
        .entry(id)
        .or_insert_with(|| {
            Rc::new(WindowPool {
                environment,
                hwnd: HWND(raw.hwnd.get() as _),
                composition: RefCell::default(),
                unavailable: Cell::default(),
                wake,
                entries: RefCell::default(),
                frame: Cell::default(),
                queued: Cell::default(),
            })
        })
        .clone();
    if first {
        cx.on_window_closed(|cx, id| {
            cx.global_mut::<Pool>().windows.remove(&id);
        })
        .detach();
    }
    pool.begin(window, cx);
    Some(pool)
}

impl WindowPool {
    fn begin(self: &Rc<Self>, window: &mut Window, cx: &mut App) {
        if self.queued.replace(true) {
            return;
        }
        self.frame.set(self.frame.get().wrapping_add(1));
        let pool = self.clone();
        window.defer(cx, move |window, cx| {
            // All paint-order observers must report before the composition commit.
            window.defer(cx, move |window, cx| {
                pool.queued.set(false);
                pool.finish(window, cx);
            });
        });
    }

    fn finish(&self, window: &mut Window, cx: &mut App) {
        let frame = self.frame.get();
        let mut entries = self.entries.borrow_mut();
        for entry in entries
            .iter()
            .filter(|entry| entry.visible(frame).is_none())
        {
            entry.detach();
        }
        if !entries.iter().any(|entry| entry.visible(frame).is_some()) {
            return;
        }
        let theme = crate::theme::component_theme(cx);
        for entry in entries.iter().filter(|entry| {
            entry
                .theme
                .borrow()
                .as_ref()
                .is_some_and(|old| **old != *theme)
        }) {
            entry.drop_image(window);
            if let Some(browser) = entry.browser.borrow().as_ref()
                && entry.page.borrow().loaded.get()
            {
                if browser.theme(&theme).is_err() {
                    entry.failed.set(true);
                }
                entry.theme.replace(Some(theme.clone()));
                entry.invalidate(Duration::from_millis(120), &self.wake);
                self.wake.refresh();
            }
        }
        let state = self.environment.borrow();
        let environment = match &*state {
            Availability::Cold => {
                drop(state);
                self.environment.replace(Availability::Starting);
                let state = self.environment.clone();
                let wake = self.wake.clone();
                if Environment::create(move |environment| {
                    state.replace(environment.map_or(Availability::Unavailable, |env| {
                        Availability::Ready(Rc::new(env))
                    }));
                    wake.refresh();
                })
                .is_err()
                {
                    self.environment.replace(Availability::Unavailable);
                    self.wake.refresh();
                }
                return;
            }
            Availability::Ready(env) => env.clone(),
            _ => return,
        };
        drop(state);
        let mut composition = self.composition.borrow_mut();
        if composition.is_none() {
            match Composition::new(self.hwnd) {
                Ok(root) => *composition = Some(Rc::new(root)),
                Err(error) => {
                    eprintln!("HTML component composition unavailable: {error}");
                    self.unavailable.set(true);
                    self.wake.refresh();
                    return;
                }
            }
        }
        let composition = composition.as_ref().unwrap();
        // Promote the largest visible regions on a tie. The rest keep their latest snapshot.
        entries.sort_by(|a, b| {
            let priority = |e: &Entry| {
                e.visible(frame).map_or(0., |l| {
                    f32::from(l.visible.size.height) * f32::from(l.visible.size.width)
                })
            };
            priority(b).total_cmp(&priority(a)).then_with(|| {
                let seen = |e: &Entry| e.seen.get().map_or(0, |(f, _)| f);
                seen(b).cmp(&seen(a))
            })
        });
        let mut candidates = Vec::with_capacity(MAX_LIVE_WEBVIEWS);
        for entry in entries.iter() {
            if entry.page.borrow().failed.get() {
                entry.failed.set(true);
            }
            if candidates.len() < MAX_LIVE_WEBVIEWS
                && entry.visible(frame).is_some()
                && !entry.failed.get()
            {
                candidates.push(entry.clone());
            }
            if entry.failed.get() {
                entry.browser.take();
            }
        }
        for entry in &candidates {
            if !entry.live_or_pending() {
                if entries.iter().filter(|e| e.live_or_pending()).count() >= MAX_LIVE_WEBVIEWS
                    && let Some(victim) = entries.iter().rev().find(|e| {
                        e.browser.borrow().is_some()
                            && !candidates.iter().any(|keep| Rc::ptr_eq(e, keep))
                    })
                {
                    victim.browser.take();
                    victim.press_reset();
                }
                if entries.iter().filter(|e| e.live_or_pending()).count() < MAX_LIVE_WEBVIEWS {
                    self.start(entry, &environment, composition.clone(), theme.clone());
                }
            }
        }
        for entry in entries.iter() {
            let Some(layout) = entry.visible(frame) else {
                continue;
            };
            let browser = entry.browser.borrow();
            let Some(browser) = browser.as_ref() else {
                continue;
            };
            let loaded = entry.page.borrow().loaded.get();
            let allowed = candidates.iter().any(|e| Rc::ptr_eq(e, entry));
            match browser.position(layout).and_then(|resized| {
                browser.attach(allowed && loaded && !entry.covered.get())?;
                Ok(resized)
            }) {
                Ok(true) => entry.invalidate(Duration::from_millis(150), &self.wake),
                Ok(false) => {}
                Err(error) => {
                    eprintln!("HTML component layout failed: {error}");
                    entry.failed.set(true);
                    entry.detach();
                    self.wake.refresh();
                }
            }
            if loaded {
                entry.snapshot(browser, &self.wake);
            }
        }
        let mut retained = 0;
        entries.retain(|entry| {
            if entry.visible(frame).is_some() || entry.live_or_pending() {
                return true;
            }
            retained += 1;
            if retained <= MAX_INACTIVE_ENTRIES {
                return true;
            }
            entry.drop_image(window);
            false
        });
    }

    fn start(
        &self,
        entry: &Rc<Entry>,
        env: &Rc<Environment>,
        root: Rc<Composition>,
        theme: Rc<ComponentTheme>,
    ) {
        entry.creating.set(true);
        let weak = Rc::downgrade(entry);
        let env_cb = env.clone();
        let wake = self.wake.clone();
        let result = Browser::create(env, self.hwnd, move |controller| {
            let Some(entry) = weak.upgrade() else {
                if let Some(controller) =
                    controller.and_then(|c| c.cast::<ICoreWebView2Controller>().ok())
                {
                    unsafe {
                        let _ = controller.Close();
                    }
                }
                return;
            };
            entry.creating.set(false);
            if let Some(controller) = controller {
                let page = Rc::new(Page::default());
                page.height.set(entry.page.borrow().height.get());
                match Browser::new(
                    controller,
                    root,
                    &env_cb,
                    &entry.source,
                    &theme,
                    page.clone(),
                    wake.clone(),
                ) {
                    Ok(browser) => {
                        entry.page.replace(page);
                        entry.theme.replace(Some(theme));
                        entry.browser.replace(Some(browser));
                        entry.invalidate(Duration::from_millis(450), &wake);
                    }
                    Err(error) => {
                        eprintln!("HTML component unavailable: {error}");
                        entry.failed.set(true);
                    }
                }
            } else {
                entry.failed.set(true);
            }
            wake.refresh();
        });
        if result.is_err() {
            entry.creating.set(false);
            entry.failed.set(true);
            self.wake.refresh();
        }
    }
}

impl Entry {
    fn press_reset(&self) {
        self.pressed.set(None);
        self.capture.set(None);
        self.capturing.set(None);
        self.revision.set(self.revision.get().wrapping_add(1));
    }
}

pub(crate) fn element(
    id: ElementId,
    source: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let pool = window_pool(window, cx)?;
    if pool.unavailable.get() || matches!(*pool.environment.borrow(), Availability::Unavailable) {
        return None;
    }
    let entry = window.with_global_id(id.clone(), |id, window| {
        window.with_element_state(id, |previous: Option<Rc<Entry>>, _| {
            let entry = previous
                .filter(|old| old.source == source)
                .or_else(|| {
                    pool.entries
                        .borrow()
                        .iter()
                        .find(|e| &e.key == id && e.source == source)
                        .cloned()
                })
                .unwrap_or_else(|| Rc::new(Entry::new(id.clone(), source.clone())));
            (entry.clone(), entry)
        })
    });
    if entry.failed.get() || entry.page.borrow().failed.get() {
        return None;
    }
    let hovered = entry.hover.get();
    let source_mode = entry.source_mode.get();
    let panel = if source_mode {
        e_native_ui::content::rich::html_source(id.clone(), &source, window, cx)
    } else {
        let height = entry.page.borrow().height.get().0;
        let radius = f32::from(crate::theme::radius(cx).lg);
        let paint = entry.clone();
        let pool_paint = pool.clone();
        let canvas = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let visible = bounds.intersect(&window.content_mask().bounds);
                if visible.is_empty() {
                    return;
                }
                let layout = Layout {
                    bounds,
                    visible,
                    scale: window.scale_factor(),
                    radius,
                };
                paint.seen.set(Some((pool_paint.frame.get(), layout)));
                let mut entries = pool_paint.entries.borrow_mut();
                if !entries.iter().any(|e| Rc::ptr_eq(e, &paint)) {
                    entries.push(paint.clone());
                }
                if let Some(image) = paint.image.borrow().clone() {
                    let _ = window.paint_image(
                        bounds,
                        bounds,
                        Corners::all(px(radius)),
                        image,
                        0,
                        false,
                    );
                }
                window
                    .observe_overdraw(bounds, cx, move |covered, _, _| paint.covered.set(covered));
            },
        )
        .size_full();
        input(
            div().w_full().h(px(height)).child(canvas),
            entry.clone(),
            pool.wake.clone(),
        )
        .into_any_element()
    };
    let hover = entry.clone();
    let toggle = entry.clone();
    let copy = entry.clone();
    let wake = pool.wake.clone();
    let colors = crate::theme::colors(cx);
    let label = if source_mode {
        crate::i18n::tr("预览", "Preview")
    } else {
        crate::i18n::tr("源码", "Source")
    };
    let copy_label = if entry.copied.get() {
        crate::i18n::tr("已复制", "Copied")
    } else {
        crate::i18n::tr("复制源码", "Copy source")
    };
    let action = move |id, label| {
        div()
            .id(id)
            .cursor_pointer()
            .px(px(6.))
            .rounded(px(4.))
            .hover(move |s| s.bg(rgb(colors.hover)))
            .child(label)
    };
    Some(
        div()
            .id(id)
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .on_hover(move |over, window, _| {
                hover.hover.set(*over);
                window.refresh();
            })
            .child(
                div()
                    .w_full()
                    .h(px(24.))
                    .flex()
                    .justify_end()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .text_color(rgb(colors.text_secondary))
                    .when(hovered, |row| {
                        row.child(action("source", label).on_click(move |_, window, _| {
                            toggle.source_mode.set(!toggle.source_mode.get());
                            toggle.detach();
                            window.refresh();
                        }))
                        .child(action("copy", copy_label).on_click(move |_, window, cx| {
                            (cx.global::<CopyText>().0)(&copy.source, cx);
                            copy.copied.set(true);
                            window.refresh();
                            let copy = Rc::downgrade(&copy);
                            wake.cx
                                .spawn(async move |cx| {
                                    cx.background_executor()
                                        .timer(Duration::from_millis(850))
                                        .await;
                                    if let Some(copy) = copy.upgrade() {
                                        copy.copied.set(false);
                                        let _ = cx.update(|window, _| window.refresh());
                                    }
                                })
                                .detach();
                        }))
                    }),
            )
            .child(panel)
            .into_any_element(),
    )
}

fn input(panel: Div, entry: Rc<Entry>, wake: Rc<Wake>) -> Div {
    let mut panel = panel;
    for (button, down, up) in [
        (
            MouseButton::Left,
            COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN,
            COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP,
        ),
        (
            MouseButton::Right,
            COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOWN,
            COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_UP,
        ),
        (
            MouseButton::Middle,
            COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_DOWN,
            COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_UP,
        ),
    ] {
        let start = entry.clone();
        let stop = entry.clone();
        let stop_out = entry.clone();
        let wake = wake.clone();
        panel = panel
            .on_mouse_down(button, move |ev, _, cx| {
                if start.browser.borrow().as_ref().is_some_and(|browser| {
                    browser.mouse(
                        down,
                        ev.position,
                        keys(Some(button), ev.modifiers),
                        0,
                        false,
                    )
                }) {
                    start.pressed.set(Some(button));
                    cx.stop_propagation();
                }
            })
            .on_mouse_up(button, move |ev, _, cx| {
                if stop.pressed.get() == Some(button)
                    && stop.browser.borrow().as_ref().is_some_and(|browser| {
                        browser.mouse(up, ev.position, keys(None, ev.modifiers), 0, true)
                    })
                {
                    stop.pressed.set(None);
                    stop.invalidate(Duration::from_millis(120), &wake);
                    cx.stop_propagation();
                }
            })
            .on_mouse_up_out(button, move |ev, _, _| {
                if stop_out.pressed.get() == Some(button) {
                    stop_out.pressed.set(None);
                    if let Some(browser) = stop_out.browser.borrow().as_ref() {
                        browser.mouse(up, ev.position, keys(None, ev.modifiers), 0, true);
                    }
                }
            });
    }
    let moving = entry.clone();
    let exiting = entry.clone();
    panel
        .on_mouse_move(move |ev, _, _| {
            if let Some(browser) = moving.browser.borrow().as_ref() {
                let pressed = moving.pressed.get();
                browser.mouse(
                    MOUSE_MOVE,
                    ev.position,
                    keys(pressed, ev.modifiers),
                    0,
                    pressed.is_some(),
                );
            }
        })
        .on_mouse_exit(move |ev, _, _| {
            if let Some(browser) = exiting.browser.borrow().as_ref()
                && exiting.pressed.get().is_none()
            {
                browser.mouse(COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE, ev.position, 0, 0, true);
            }
        })
        .on_scroll(move |ev, _, cx| {
            if !entry.page.borrow().height.get().1 {
                return;
            }
            let delta = match ev.delta {
                ScrollDelta::Lines(lines) => lines.y * 120.,
                ScrollDelta::Pixels(pixels) => f32::from(pixels.y) * 3.,
            };
            if delta != 0.
                && entry.browser.borrow().as_ref().is_some_and(|browser| {
                    browser.mouse(
                        COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL,
                        ev.position,
                        keys(entry.pressed.get(), ev.modifiers),
                        delta.round() as i32 as u32,
                        false,
                    )
                })
            {
                cx.stop_propagation();
            }
        })
}

fn keys(button: Option<MouseButton>, mods: Modifiers) -> i32 {
    let mouse = match button {
        Some(MouseButton::Left) => 1,
        Some(MouseButton::Right) => 2,
        Some(MouseButton::Middle) => 16,
        _ => 0,
    };
    mouse | (i32::from(mods.shift) * 4) | (i32::from(mods.control) * 8)
}
