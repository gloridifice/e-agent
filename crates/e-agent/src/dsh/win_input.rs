//! DSH executable's narrow Windows console shim for shared terminal input.

use e_tui::runtime::input::vt::NativeMods;

pub fn native_mods() -> NativeMods {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use winapi::um::winuser::{
        GetAsyncKeyState, VK_BACK, VK_CONTROL, VK_DOWN, VK_MENU, VK_SHIFT, VK_UP,
    };

    const VK_V: i32 = b'V' as i32;

    fn down(key: i32) -> bool {
        // SAFETY: `GetAsyncKeyState` accepts a virtual-key code and has no
        // pointer or lifetime preconditions.
        unsafe { (GetAsyncKeyState(key) as u16) & 0x8000 != 0 }
    }

    // The shortcut watcher also samples between reads, when VT sends no key-up.
    static RELEASES: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
    let arrows = std::array::from_fn(|i| {
        if down([VK_UP, VK_DOWN][i]) {
            Some(RELEASES[i].load(Relaxed))
        } else {
            RELEASES[i].fetch_add(1, Relaxed);
            None
        }
    });
    NativeMods {
        arrows,
        shift: down(VK_SHIFT),
        ctrl: down(VK_CONTROL),
        alt: down(VK_MENU),
        paste: down(VK_CONTROL) && down(VK_V),
        back: down(VK_BACK),
    }
}

pub fn enable_virtual_terminal_input() -> std::io::Result<()> {
    use winapi::um::consoleapi::{GetConsoleMode, SetConsoleMode};
    use winapi::um::handleapi::INVALID_HANDLE_VALUE;
    use winapi::um::processenv::GetStdHandle;
    use winapi::um::winbase::STD_INPUT_HANDLE;
    use winapi::um::wincon::ENABLE_VIRTUAL_TERMINAL_INPUT;

    // SAFETY: the standard-input handle is validated before it is passed to
    // console mode APIs, and the mode pointer refers to a live local `u32`.
    unsafe {
        let handle = GetStdHandle(STD_INPUT_HANDLE);
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let mut mode = 0;
        if GetConsoleMode(handle, &mut mode) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_INPUT) == 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}
