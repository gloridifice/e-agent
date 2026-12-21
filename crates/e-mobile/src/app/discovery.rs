use super::*;
use std::{
    collections::BTreeMap,
    ffi::{CStr, c_char, c_void},
    net::SocketAddrV4,
    rc::Rc,
};
use tokio::sync::watch;

#[derive(Clone, PartialEq)]
pub(super) struct Hint {
    pub server: ServerId,
    pub name: String,
    pub address: SocketAddrV4,
}

type Hints = BTreeMap<String, Hint>;
type Callback =
    unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char, *const c_char);

unsafe extern "C" {
    fn e_discover(context: *mut c_void, hint: Callback) -> *mut c_void;
    fn e_stop_discovery(handle: *mut c_void);
}

pub(super) fn label() -> &'static str {
    localized("局域网设备", "LAN devices")
}

unsafe extern "C" fn changed(
    context: *mut c_void,
    key: *const c_char,
    id: *const c_char,
    name: *const c_char,
    address: *const c_char,
) {
    // Network.framework supplies borrowed strings only for the duration of this callback.
    let text = |p: *const c_char| {
        (!p.is_null())
            .then(|| unsafe { CStr::from_ptr(p) }.to_str().ok())
            .flatten()
    };
    let Some(key) = text(key) else { return };
    let hint = (|| {
        let address = text(address)?.parse::<SocketAddrV4>().ok()?;
        let name = text(name)?;
        if address.port() == 0
            || !(address.ip().is_private() || address.ip().is_link_local())
            || !e_runtime::lan::discovery::valid_name(name)
        {
            return None;
        }
        Some(Hint {
            server: text(id)?.parse().ok()?,
            name: name.to_owned(),
            address,
        })
    })();
    let tx = unsafe { &*context.cast::<watch::Sender<Hints>>() };
    tx.send_if_modified(|hints| {
        if let Some(hint) = hint {
            if hints.get(key) == Some(&hint) || (hints.len() >= 32 && !hints.contains_key(key)) {
                return false;
            }
            hints.insert(key.to_owned(), hint);
            true
        } else {
            hints.remove(key).is_some()
        }
    });
}

pub(super) struct Browser {
    handle: *mut c_void,
    tx: Rc<watch::Sender<Hints>>,
    _updates: Task<()>,
}

impl Browser {
    pub fn new(cx: &mut Context<Mobile>) -> Self {
        let (tx, mut rx) = watch::channel(Hints::new());
        let tx = Rc::new(tx);
        let handle = unsafe { e_discover(Rc::as_ptr(&tx).cast_mut().cast(), changed) };
        let updates = cx.spawn(async move |this, cx| {
            while rx.changed().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        Self {
            handle,
            tx,
            _updates: updates,
        }
    }

    pub fn nearby(&self, devices: &VisitorState) -> Vec<Hint> {
        let mut seen: std::collections::HashSet<_> =
            devices.outgoing.iter().map(|h| h.server.clone()).collect();
        let mut hints: Vec<_> = self
            .tx
            .borrow()
            .values()
            .filter(|h| seen.insert(h.server.clone()))
            .cloned()
            .collect();
        hints.sort_by(|a, b| (&a.name, a.address).cmp(&(&b.name, b.address)));
        hints
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        // Both callbacks and teardown run on the main queue. Invalidate the weak owner before freeing tx.
        unsafe { e_stop_discovery(self.handle) };
    }
}
