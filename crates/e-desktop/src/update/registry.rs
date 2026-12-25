use super::manifest::{Channel, Trust};
use std::path::Path;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW, RegSetKeyValueW,
};

pub(super) fn refresh_version(install: &Path, pin: &Trust, version: &str) {
    if pin.label == "rehearsal" {
        return;
    }
    let suffix = if pin.channel == Channel::Preview {
        "-preview"
    } else {
        ""
    };
    let key = wide(&format!(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\gloridifice.e-desktop{suffix}_is1"
    ));
    let location = wide("InstallLocation");
    let mut installed = vec![0u16; 32768];
    let mut size = (installed.len() * size_of::<u16>()) as u32;
    // The UTF-16 strings and writable buffer are valid through the synchronous call.
    if unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            location.as_ptr(),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            std::ptr::null_mut(),
            installed.as_mut_ptr().cast(),
            &mut size,
        )
    } != 0
    {
        return;
    }
    let installed = String::from_utf16_lossy(&installed[..size as usize / 2]);
    if !std::fs::canonicalize(installed.trim_end_matches('\0'))
        .is_ok_and(|path| install.canonicalize().is_ok_and(|install| install == path))
    {
        return;
    }
    let value = wide("DisplayVersion");
    let version = wide(version);
    // The native x64 process writes to the same registry view as 64-bit Setup.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            REG_SZ,
            version.as_ptr().cast(),
            (version.len() * size_of::<u16>()) as u32,
        )
    };
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}
