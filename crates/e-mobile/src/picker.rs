use e_runtime::remote_resources::{MAX_RESOURCE_BYTES, UploadKind};
use std::{ffi::c_void, sync::Arc};
use tokio::sync::oneshot;

#[derive(Clone)]
pub struct File {
    pub kind: UploadKind,
    pub bytes: Arc<[u8]>,
}

type Outcome = Result<Option<File>, &'static str>;
type Callback = unsafe extern "C" fn(*mut c_void, *const u8, usize, i32);
unsafe extern "C" {
    fn e_pick_file(context: *mut c_void, limit: usize, photo: bool, callback: Callback);
    fn e_paste_image(context: *mut c_void, callback: Callback);
}

#[derive(Clone, Copy)]
pub enum Source {
    Photo,
    Clipboard,
    File,
}

pub fn pick(source: Source) -> oneshot::Receiver<Outcome> {
    let (tx, rx) = oneshot::channel();
    // UIKit owns this sender until selection, cancellation, or presentation failure.
    unsafe {
        let context = Box::into_raw(Box::new(tx)).cast();
        if matches!(source, Source::Clipboard) {
            e_paste_image(context, finish);
        } else {
            e_pick_file(
                context,
                MAX_RESOURCE_BYTES as usize,
                matches!(source, Source::Photo),
                finish,
            );
        }
    }
    rx
}

unsafe extern "C" fn finish(context: *mut c_void, data: *const u8, len: usize, kind: i32) {
    // EImport calls back exactly once and holds NSData for the duration of the call.
    let tx = unsafe { Box::from_raw(context.cast::<oneshot::Sender<Outcome>>()) };
    let result = if kind == 0 {
        Ok(None)
    } else if data.is_null() || len == 0 || len as u64 > MAX_RESOURCE_BYTES {
        Err("File empty, too large or unavailable.")
    } else {
        let bytes = Arc::from(unsafe { std::slice::from_raw_parts(data, len) });
        Ok(Some(File {
            kind: if kind == 2 {
                UploadKind::Image
            } else {
                UploadKind::File
            },
            bytes,
        }))
    };
    let _ = tx.send(result);
}
