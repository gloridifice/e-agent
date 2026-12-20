//! A private, launcher-owned acceptance session for Windows fixtures.
mod input;
mod platform;
mod protocol;

use crate::desktop::Desktop;
use anyhow::{Context as _, Result, ensure};
use protocol::{Command, Reply};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::*,
};
use yummy_gpui::kit::*;

pub(crate) struct Hidden;
impl Global for Hidden {}

pub(super) fn run(
    open: impl FnOnce(&mut App) -> Result<(AnyWindowHandle, Entity<Desktop>)> + 'static,
) -> Result<()> {
    let result = Rc::new(Cell::new(None));
    let exit = result.clone();
    platform::application()?
        .with_assets(e_native_ui::NativeAssets)
        .run(move |cx| {
            cx.set_global(Hidden);
            let startup = open(cx).and_then(|(handle, view)| {
                cx.update_window(handle, |_, w, cx| (w.to_async(cx), view))
            });
            cx.spawn(async move |cx| {
                let outcome = match startup {
                    Ok((mut window, view)) => serve(&mut window, view).await,
                    Err(error) => Err(error),
                };
                exit.set(Some(outcome));
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    result
        .take()
        .context("hidden desktop closed unexpectedly")?
}

async fn serve(window: &mut AsyncWindowContext, view: Entity<Desktop>) -> Result<()> {
    // A hidden Windows window only stores its initial placement until activation.
    let scale = window.update(|w, _| w.scale_factor())?;
    resize(
        window,
        (1200. * scale).round() as u32,
        (800. * scale).round() as u32,
    )?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        tick(window).await?;
        if window.update(|_, cx| view.read(cx).loaded)? {
            break;
        }
        ensure!(Instant::now() < deadline, "fixture did not load");
    }
    tick(window).await?;
    let mut ready = window.update(|w, _| status(w))??;
    ready["event"] = "ready".into();
    protocol::run(ready, async |command| {
        #[cfg(all(debug_assertions, feature = "acceptance"))]
        if matches!(command, Command::Observe {}) {
            return window
                .update(|_, cx| Reply::Json(crate::acceptance::observe(view.read(cx), cx)));
        }
        execute(command, window).await
    })
    .await
}

fn frame(w: &mut Window, cx: &mut App) -> Result<()> {
    hwnd(w)?;
    // A hidden HWND need not receive WM_PAINT. Build the scene without presenting.
    w.simulate_next_frame(cx);
    w.draw(cx).clear(cx);
    Ok(())
}

async fn tick(window: &mut AsyncWindowContext) -> Result<()> {
    window
        .background_executor()
        .timer(Duration::from_millis(16))
        .await;
    window.update(frame)?
}

async fn execute(command: Command, window: &mut AsyncWindowContext) -> Result<Reply> {
    window.update(frame)??;
    match command {
        #[cfg(all(debug_assertions, feature = "acceptance"))]
        Command::Observe {} => unreachable!(),
        Command::Status {} => return Ok(Reply::Json(window.update(|w, _| status(w))??)),
        Command::Screenshot {} => {
            return window.update(|w, _| {
                let info = status(w)?;
                let image = w.render_to_image()?;
                ensure!(
                    info["width"] == image.width() && info["height"] == image.height(),
                    "stale render target"
                );
                Ok(Reply::Png(info, image))
            })?;
        }
        Command::Resize { width, height } => {
            ensure!(
                (1..=4096).contains(&width) && (1..=4096).contains(&height),
                "invalid client size"
            );
            resize(window, width, height)?;
            tick(window).await?;
            return Ok(Reply::Json(window.update(|w, _| status(w))??));
        }
        Command::Wait { ms } => {
            ensure!(ms <= 10_000, "wait exceeds 10000 ms");
            let deadline = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < deadline {
                tick(window).await?;
            }
        }
        Command::Move { x, y } => window.update(|w, cx| input::hover(w, cx, x, y))??,
        Command::Click(click) => window.update(|w, cx| input::click(w, cx, click))??,
        Command::Scroll { x, y, dx, dy } => {
            window.update(|w, cx| input::scroll(w, cx, x, y, dx, dy))??
        }
        Command::Drag { x, y, to_x, to_y } => input::drag(window, x, y, to_x, to_y).await?,
        Command::Key { key } => window.update(|w, cx| input::key(w, cx, &key))??,
        Command::Text { text } => window.update(|w, cx| input::text(w, cx, text))??,
        Command::Quit {} => return Ok(Reply::Json(json!({"ok":true}))),
    }
    tick(window).await?;
    Ok(Reply::Json(json!({"ok":true})))
}

fn hwnd(w: &Window) -> Result<HWND> {
    let handle = HasWindowHandle::window_handle(w).map_err(|error| anyhow::anyhow!("{error}"))?;
    let RawWindowHandle::Win32(raw) = handle.as_raw() else {
        anyhow::bail!("expected a Windows window");
    };
    let hwnd = raw.hwnd.get() as HWND;
    ensure!(
        unsafe { IsWindowVisible(hwnd) == 0 && GetForegroundWindow() != hwnd },
        "test window is no longer hidden"
    );
    let mut gui = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetGUIThreadInfo(GetCurrentThreadId(), &mut gui) } == 0 {
        return Err(std::io::Error::last_os_error()).context("checking hidden input isolation");
    }
    ensure!(
        gui.hwndActive.is_null() && gui.hwndFocus.is_null() && gui.hwndCapture.is_null(),
        "hidden desktop acquired native focus or mouse capture"
    );
    Ok(hwnd)
}

fn status(w: &Window) -> Result<Value> {
    let hwnd = hwnd(w)?;
    let mut rect = RECT::default();
    ensure!(
        unsafe { GetClientRect(hwnd, &mut rect) } != 0,
        "could not measure client"
    );
    Ok(
        json!({"ok": true, "pid": std::process::id(), "hidden": true, "width": rect.right,
        "height": rect.bottom, "scale": w.scale_factor()}),
    )
}

fn resize(window: &mut AsyncWindowContext, width: u32, height: u32) -> Result<()> {
    let hwnd = window.update(|w, _| hwnd(w))??;
    let mut outer = RECT::default();
    let mut client = RECT::default();
    // SetWindowPos synchronously dispatches WM_SIZE, so release GPUI's window borrow first.
    unsafe {
        if GetWindowRect(hwnd, &mut outer) == 0
            || GetClientRect(hwnd, &mut client) == 0
            || SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                width as i32 + outer.right - outer.left - client.right,
                height as i32 + outer.bottom - outer.top - client.bottom,
                SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
            ) == 0
        {
            return Err(std::io::Error::last_os_error()).context("sizing hidden client");
        }
    }
    window.update(input::reset)
}
