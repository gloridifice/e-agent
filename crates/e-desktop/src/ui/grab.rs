use super::*;

// GPUI on Windows maps both hand styles to the arrow. Use the same clipped
// hit testing as the tab and corner, with the close button taking precedence.
#[cfg(windows)]
#[derive(Default)]
struct Hover(bool);
#[cfg(windows)]
impl Global for Hover {}

#[cfg(windows)]
pub(super) fn target(grabbable: bool) -> impl IntoElement {
    canvas(
        |bounds, w, _| w.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hit, w, cx| {
            // Escape cancels the drag without moving the pointer.
            let pointer = w.mouse_position();
            if hit.is_hovered(w)
                || (w.last_input_was_keyboard()
                    && hit.bounds.contains(&pointer)
                    && hit.content_mask.bounds.contains(&pointer))
            {
                cx.default_global::<Hover>().0 = grabbable;
            }
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(not(windows))]
pub(super) fn target(_: bool) -> impl IntoElement {
    Empty
}

pub(super) fn cursor(held: bool, allow_hover: bool) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |_, _, w, cx| {
            if held {
                w.set_window_cursor_style(CursorStyle::ClosedHand);
            }
            #[cfg(windows)]
            {
                let over = std::mem::take(&mut cx.default_global::<Hover>().0);
                let hand = if !w.is_window_active() {
                    None
                } else if held {
                    Some(3)
                } else if allow_hover && over {
                    Some(2)
                } else {
                    None
                };
                native::apply(w, hand);
            }
            #[cfg(not(windows))]
            let _ = (allow_hover, cx);
        },
    )
    .absolute()
    .size_0()
}

#[cfg(windows)]
mod native {
    use super::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::{DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    };

    unsafe extern "system" fn hand(
        hwnd: HWND,
        msg: u32,
        wp: WPARAM,
        lp: LPARAM,
        id: usize,
        cursor: usize,
    ) -> LRESULT {
        // Only override the client area. Keep native frame hit testing intact.
        unsafe {
            if msg == WM_SETCURSOR && lp as u16 == HTCLIENT as u16 {
                SetCursor(cursor as HCURSOR);
                return 1;
            }
            if msg == WM_NCDESTROY {
                RemoveWindowSubclass(hwnd, Some(hand), id);
            }
            DefSubclassProc(hwnd, msg, wp, lp)
        }
    }

    pub(super) fn apply(window: &Window, resource: Option<usize>) {
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let hwnd = handle.hwnd.get() as HWND;
        // Paint runs on the window thread. Only shared executable resources
        // are passed to the subclass; no Rust references outlive this call.
        unsafe {
            let mut previous = 0;
            GetWindowSubclass(hwnd, Some(hand), 1, &mut previous);
            if let Some(resource) = resource {
                let cursor =
                    LoadCursorW(GetModuleHandleW(std::ptr::null()), resource as *const u16);
                if !cursor.is_null()
                    && previous != cursor as usize
                    && SetWindowSubclass(hwnd, Some(hand), 1, cursor as usize) != 0
                {
                    SetCursor(cursor);
                }
            } else if previous != 0 {
                RemoveWindowSubclass(hwnd, Some(hand), 1);
                if window.is_window_active() {
                    PostMessageW(hwnd, WM_SETCURSOR, hwnd as usize, HTCLIENT as isize);
                }
            }
        }
    }
}
