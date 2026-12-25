#[cfg(windows)]
mod browser;
#[cfg(any(windows, test))]
mod document;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub(crate) use self::windows::{begin_frame, element};
